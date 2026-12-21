#!/usr/bin/env python3
"""Generate pinned P13 reference inventories and synthetic fixtures.

Reads EmuFramework and the Formalys-EMU input pack as reference data only.
Writes committed files under tests/parity/. Does not start Formalys or Emu.
"""

from __future__ import annotations

import csv
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PARITY = ROOT / "tests" / "parity"
REFERENCE = PARITY / "reference"
FIXTURES = PARITY / "fixtures"
EMU_ROOT = Path(os.environ.get("PARITY_EMU_ROOT", "/home/dbvadmin/doxbev/development/emu-framework"))
INPUT_ROOT = Path(os.environ.get("PARITY_INPUT_ROOT", "/home/dbvadmin/Documents/Formalys-EMU-20261221"))
PINNED_COMMIT = "767906e96bc5d60b5a7220867aa6c78f474c66ba"
PINNED_VERSION = "1.4.8"

COMMON = {"app": "Sales", "model": "SalesCore", "layer": "DEV", "label": "Synthetic"}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    digest.update(path.read_bytes())
    return digest.hexdigest()


def write_json(path: Path, payload: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def read_csv(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8-sig") as handle:
        return list(csv.DictReader(handle))


def extract_ast() -> dict:
    script = ROOT / "scripts" / "parity" / "extract_reference.mjs"
    raw = subprocess.check_output(
        ["node", str(script), "--emu-root", str(EMU_ROOT)],
        cwd=ROOT,
        text=True,
    )
    return json.loads(raw)


def kinds_from_schema(schema: dict) -> list[dict]:
    items = []
    for entry in schema["metadataArtifactSchema"]["anyOf"]:
        kind = entry["properties"]["kind"]["const"]
        required = list(entry.get("required", []))
        optional = [name for name in entry["properties"] if name not in required]
        items.append({"kind": kind, "required": required, "optional": optional})
    return items


def artifact_fixtures() -> tuple[dict[str, dict], dict[str, dict], dict[str, dict]]:
    eight_fields = [
        {"name": "code", "type": "string", "mandatory": True, "maxLength": 40},
        {"name": "qty", "type": "int", "mandatory": True},
        {"name": "price", "type": "real"},
        {"name": "paid", "type": "boolean"},
        {"name": "orderDate", "type": "date"},
        {"name": "postedAt", "type": "datetime"},
        {"name": "status", "type": "enum", "enumName": "SalesStatus"},
        {
            "name": "customer",
            "type": "reference",
            "reference": {"table": "PAR_Customer", "displayField": "name", "onDelete": "restrict"},
        },
    ]
    minimal = {
        "app": {"kind": "app", "name": "Sales"},
        "table": {"kind": "table", "name": "PAR_Customer", "fields": [{"name": "name", "type": "string"}]},
        "enum": {"kind": "enum", "name": "SalesStatus", "values": [{"name": "Open", "value": 0}]},
        "form": {"kind": "form", "name": "PAR_CustomerForm", "table": "PAR_Customer"},
        "menu": {"kind": "menu", "name": "PAR_SalesMenu", "items": [{"label": "Customers", "form": "PAR_CustomerForm"}]},
        "privilege": {"kind": "privilege", "name": "PAR_SalesRead"},
        "duty": {"kind": "duty", "name": "PAR_SalesDuty", "privileges": ["PAR_SalesRead"]},
        "role": {"kind": "role", "name": "PAR_SalesClerk"},
        "translation": {
            "kind": "translation",
            "name": "PAR_SalesTh",
            "locale": "th",
            "resources": {"table.PAR_Customer.label": "ลูกค้า"},
        },
        "dataEntity": {
            "kind": "dataEntity",
            "name": "PAR_CustomerEntity",
            "rootTable": "PAR_Customer",
            "businessKey": ["name"],
            "fields": ["name"],
        },
        "script": {"kind": "script", "name": "PAR_CustomerScript", "code": "export function initValue() {}"},
        "function": {
            "kind": "function",
            "name": "PAR_Ping",
            "code": "export default function ping() { return { ok: true }; }",
        },
        "view": {
            "kind": "view",
            "name": "PAR_CustomerView",
            "source": {"table": "PAR_Customer", "alias": "c"},
            "columns": [{"name": "name", "expression": {"type": "field", "ref": "c.name"}}],
        },
        "chart": {
            "kind": "chart",
            "name": "PAR_CustomerCount",
            "type": "kpi",
            "view": "PAR_CustomerView",
            "measures": [{"field": "name"}],
        },
        "report": {
            "kind": "report",
            "name": "PAR_CustomerReport",
            "dataSource": "PAR_Customer",
            "bands": [{"kind": "detail", "height": 20, "elements": []}],
        },
        "tableExtension": {"kind": "tableExtension", "name": "PAR_CustomerNote", "table": "PAR_Customer"},
        "enumExtension": {
            "kind": "enumExtension",
            "name": "PAR_SalesStatusHold",
            "enum": "SalesStatus",
            "values": [{"name": "Hold", "value": 2}],
        },
        "formExtension": {"kind": "formExtension", "name": "PAR_CustomerFormExtra", "form": "PAR_CustomerForm"},
        "menuExtension": {"kind": "menuExtension", "name": "PAR_SalesMenuExtra", "menu": "PAR_SalesMenu"},
        "privilegeExtension": {
            "kind": "privilegeExtension",
            "name": "PAR_SalesReadExtra",
            "privilege": "PAR_SalesRead",
        },
        "dutyExtension": {"kind": "dutyExtension", "name": "PAR_SalesDutyExtra", "duty": "PAR_SalesDuty"},
        "roleExtension": {"kind": "roleExtension", "name": "PAR_SalesClerkExtra", "role": "PAR_SalesClerk"},
        "dataEntityExtension": {
            "kind": "dataEntityExtension",
            "name": "PAR_CustomerEntityExtra",
            "dataEntity": "PAR_CustomerEntity",
        },
        "scriptExtension": {
            "kind": "scriptExtension",
            "name": "PAR_CustomerScriptExtra",
            "script": "PAR_CustomerScript",
            "code": "export function validateWrite() { return true; }",
        },
        "functionExtension": {
            "kind": "functionExtension",
            "name": "PAR_PingExtra",
            "function": "PAR_Ping",
            "code": "export default function wrap(args, next) { return next(args); }",
        },
        "viewExtension": {"kind": "viewExtension", "name": "PAR_CustomerViewExtra", "view": "PAR_CustomerView"},
        "chartExtension": {"kind": "chartExtension", "name": "PAR_CustomerCountExtra", "chart": "PAR_CustomerCount"},
    }
    full = {
        "app": {
            "kind": "app",
            "name": "Sales",
            "label": "Sales",
            "defaultLocale": "en",
            "icon": "app",
            "dependsOn": ["Stock"],
            "models": [
                {"name": "SalesCore", "label": "Sales core", "layer": "ISV", "license": {"vendor": "ExampleVendor"}},
                {"name": "SalesLocal", "label": "Sales local", "layer": "DEV"},
            ],
        },
        "table": {
            "kind": "table",
            "name": "PAR_SalesOrder",
            **COMMON,
            "titleField": "code",
            "fields": eight_fields
            + [
                {
                    "name": "secretNote",
                    "type": "string",
                    "encrypted": True,
                    "multiline": True,
                    "label": "Secret note",
                }
            ],
            "indexes": [{"name": "PAR_SalesOrder_code", "fields": ["code"], "unique": True}],
        },
        "enum": {
            "kind": "enum",
            "name": "SalesStatus",
            **COMMON,
            "values": [
                {"name": "Open", "value": 0, "label": "Open"},
                {"name": "Posted", "value": 1, "label": "Posted"},
            ],
        },
        "form": {
            "kind": "form",
            "name": "PAR_SalesOrderForm",
            "table": "PAR_SalesOrder",
            **COMMON,
            "listFields": ["code", "status", "customer"],
            "filterFields": ["status", "orderDate"],
            "groups": [{"id": "header", "label": "Header", "fields": ["code", "qty", "price", "paid"]}],
            "charts": [{"id": "kpi", "chart": "PAR_SalesKpi", "width": "half"}],
            "actions": [
                {
                    "id": "post",
                    "label": "Post",
                    "type": "function",
                    "target": "PAR_PostOrder",
                    "privilege": "PAR_SalesWrite",
                }
            ],
            "lines": [
                {
                    "id": "lines",
                    "label": "Lines",
                    "table": "PAR_SalesOrderLine",
                    "refField": "order",
                    "fields": ["item", "qty"],
                    "aggregates": [{"fn": "sum", "field": "qty", "label": "Qty"}],
                }
            ],
        },
        "menu": {
            "kind": "menu",
            "name": "PAR_SalesMenu",
            **COMMON,
            "items": [
                {
                    "id": "sales-root",
                    "label": "Sales",
                    "icon": "grid",
                    "target": {"type": "group"},
                    "items": [
                        {
                            "id": "orders",
                            "label": "Orders",
                            "parentId": "sales-root",
                            "target": {"type": "form", "name": "PAR_SalesOrderForm"},
                        }
                    ],
                }
            ],
        },
        "privilege": {
            "kind": "privilege",
            "name": "PAR_SalesWrite",
            **COMMON,
            "tablePermissions": [
                {"table": "PAR_SalesOrder", "read": True, "create": True, "update": True, "delete": False}
            ],
            "forms": ["PAR_SalesOrderForm"],
            "functions": ["PAR_PostOrder"],
            "reports": ["PAR_SalesOrderReport"],
            "views": ["PAR_SalesOrderView"],
        },
        "duty": {
            "kind": "duty",
            "name": "PAR_SalesDuty",
            **COMMON,
            "privileges": ["PAR_SalesWrite"],
        },
        "role": {
            "kind": "role",
            "name": "PAR_SalesClerk",
            **COMMON,
            "duties": ["PAR_SalesDuty"],
            "privileges": ["PAR_SalesRead"],
        },
        "translation": {
            "kind": "translation",
            "name": "PAR_SalesThTH",
            **COMMON,
            "locale": "th-TH",
            "resources": {
                "table.PAR_SalesOrder.label": "ใบขาย",
                "form.PAR_SalesOrderForm.label": "ใบขาย",
            },
        },
        "dataEntity": {
            "kind": "dataEntity",
            "name": "PAR_SalesOrderEntity",
            **COMMON,
            "rootTable": "PAR_SalesOrder",
            "businessKey": ["code"],
            "fields": ["code", "qty", "status", "customer"],
            "lines": [
                {
                    "name": "lines",
                    "table": "PAR_SalesOrderLine",
                    "parentReference": "order",
                    "fields": ["item", "qty"],
                    "lineKeys": ["item"],
                }
            ],
            "archiveEligible": True,
            "businessDateField": "orderDate",
        },
        "script": {
            "kind": "script",
            "name": "PAR_SalesOrderScript",
            **COMMON,
            "code": "export function initValue(record) { record.paid = false; }\nexport function validateWrite() { return true; }",
        },
        "function": {
            "kind": "function",
            "name": "PAR_PostOrder",
            **COMMON,
            "code": "export default function post(args) { return { posted: true, id: args.id }; }",
            "executionMode": "transactional",
            "privileges": ["PAR_SalesWrite"],
            "imageInput": {"table": "PAR_SalesOrder", "recordIdArgument": "id", "multiple": False},
        },
        "view": {
            "kind": "view",
            "name": "PAR_SalesOrderView",
            **COMMON,
            "source": {"table": "PAR_SalesOrder", "alias": "o"},
            "joins": [
                {
                    "type": "left",
                    "table": "PAR_Customer",
                    "alias": "c",
                    "on": [{"left": "o.customer", "right": "c.id"}],
                }
            ],
            "columns": [
                {"name": "code", "label": "Code", "expression": {"type": "field", "ref": "o.code"}},
                {"name": "qty", "expression": {"type": "field", "ref": "o.qty"}},
                {"name": "customerName", "expression": {"type": "field", "ref": "c.name"}},
                {"name": "orders", "expression": {"type": "aggregate", "fn": "count"}},
            ],
            "parameters": [{"name": "status", "type": "int", "required": False}],
            "filters": [{"ref": "o.status", "operator": "eq", "value": {"parameter": "status"}}],
            "groupBy": ["o.code"],
            "orderBy": [{"column": "code", "direction": "asc"}],
        },
        "chart": {
            "kind": "chart",
            "name": "PAR_SalesByStatus",
            **COMMON,
            "type": "bar",
            "view": "PAR_SalesOrderView",
            "dimension": "code",
            "measures": [{"field": "qty", "label": "Quantity", "color": "#336699"}],
            "legend": True,
            "stacked": False,
        },
        "report": {
            "kind": "report",
            "name": "PAR_SalesOrderReport",
            **COMMON,
            "dataSource": "PAR_SalesOrder",
            "defaultFont": "Noto Sans Thai",
            "privileges": ["PAR_SalesWrite"],
            "layoutVersion": 2,
            "designUnit": "px",
            "assets": [
                {
                    "id": "logo",
                    "name": "logo.png",
                    "mimeType": "image/png",
                    "dataBase64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
                }
            ],
            "page": {
                "size": "A4",
                "orientation": "portrait",
                "margins": [36, 36, 36, 36],
            },
            "bands": [
                {
                    "kind": "pageHeader",
                    "displayOn": "everyPage",
                    "height": 24,
                    "elements": [
                        {
                            "id": "title",
                            "type": "text",
                            "x": 0,
                            "y": 0,
                            "width": 200,
                            "height": 18,
                            "text": "ใบขาย",
                        }
                    ],
                },
                {
                    "kind": "detail",
                    "layout": "tablix",
                    "height": 40,
                    "elements": [],
                    "tablix": {
                        "columns": [
                            {"field": "code", "label": "Code", "width": 80},
                            {"field": "qty", "label": "Qty", "width": 40, "align": "right"},
                        ],
                        "headerHeight": 16,
                        "rowHeight": 14,
                    },
                },
                {
                    "kind": "pageFooter",
                    "displayOn": "everyPage",
                    "height": 16,
                    "elements": [
                        {
                            "id": "logo",
                            "type": "image",
                            "x": 0,
                            "y": 0,
                            "width": 16,
                            "height": 16,
                            "image": {"source": "asset", "assetId": "logo", "fit": "contain"},
                        }
                    ],
                },
            ],
            "lineSources": [
                {
                    "table": "PAR_SalesOrderLine",
                    "refField": "order",
                    "bands": [
                        {
                            "kind": "detail",
                            "height": 16,
                            "elements": [
                                {
                                    "id": "item",
                                    "type": "field",
                                    "x": 0,
                                    "y": 0,
                                    "width": 120,
                                    "height": 14,
                                    "field": "item",
                                }
                            ],
                        }
                    ],
                }
            ],
            "parameters": [{"field": "status", "operator": "eq"}],
        },
        "tableExtension": {
            "kind": "tableExtension",
            "name": "PAR_SalesOrderCus",
            "table": "PAR_SalesOrder",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer fields",
            "fields": [{"name": "customerRef", "type": "string", "maxLength": 40, "label": "Customer ref"}],
            "indexes": [{"name": "PAR_SalesOrder_customerRef", "fields": ["customerRef"]}],
            "fieldOverrides": [{"field": "price", "label": "Unit price", "allowEdit": True}],
        },
        "enumExtension": {
            "kind": "enumExtension",
            "name": "PAR_SalesStatusCus",
            "enum": "SalesStatus",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer status labels",
            "values": [{"name": "Cancelled", "value": 3, "label": "Cancelled"}],
            "valueOverrides": [{"name": "Open", "label": "เปิด"}],
        },
        "formExtension": {
            "kind": "formExtension",
            "name": "PAR_SalesOrderFormCus",
            "form": "PAR_SalesOrderForm",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer form",
            "listFields": ["customerRef"],
            "filterFields": ["paid"],
            "groups": [{"id": "cus", "label": "Customer", "fields": ["customerRef"]}],
            "charts": [{"id": "cus-kpi", "chart": "PAR_SalesByStatus", "width": "full"}],
            "actions": [{"id": "cus-print", "label": "Print", "type": "report", "target": "PAR_SalesOrderReport"}],
            "lines": [
                {
                    "id": "notes",
                    "label": "Notes",
                    "table": "PAR_SalesOrderNote",
                    "refField": "order",
                    "fields": ["text"],
                }
            ],
            "elementOverrides": [{"targetId": "header", "label": "หัวเอกสาร", "order": 1}],
            "lineOverrides": [{"targetId": "lines", "label": "รายการ"}],
        },
        "menuExtension": {
            "kind": "menuExtension",
            "name": "PAR_SalesMenuCus",
            "menu": "PAR_SalesMenu",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer menu",
            "items": [
                {
                    "id": "customer-home",
                    "label": "Customer home",
                    "target": {"type": "form", "name": "PAR_SalesOrderForm"},
                }
            ],
            "insertions": [
                {
                    "path": ["sales-root"],
                    "items": [
                        {
                            "id": "posted",
                            "label": "Posted",
                            "target": {"type": "form", "name": "PAR_SalesOrderForm"},
                        }
                    ],
                }
            ],
            "itemOverrides": [{"targetId": "orders", "label": "ใบขาย", "visible": True}],
        },
        "privilegeExtension": {
            "kind": "privilegeExtension",
            "name": "PAR_SalesWriteCus",
            "privilege": "PAR_SalesWrite",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer privilege",
            "tablePermissions": [{"table": "PAR_SalesOrder", "delete": True}],
            "forms": ["PAR_SalesOrderForm"],
            "functions": ["PAR_PostOrder"],
            "reports": ["PAR_SalesOrderReport"],
            "views": ["PAR_SalesOrderView"],
        },
        "dutyExtension": {
            "kind": "dutyExtension",
            "name": "PAR_SalesDutyCus",
            "duty": "PAR_SalesDuty",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer duty",
            "privileges": ["PAR_SalesRead"],
        },
        "roleExtension": {
            "kind": "roleExtension",
            "name": "PAR_SalesClerkCus",
            "role": "PAR_SalesClerk",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer role",
            "duties": ["PAR_SalesDuty"],
            "privileges": ["PAR_SalesRead"],
        },
        "dataEntityExtension": {
            "kind": "dataEntityExtension",
            "name": "PAR_SalesOrderEntityCus",
            "dataEntity": "PAR_SalesOrderEntity",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer entity fields",
            "fields": ["customerRef"],
            "lines": [
                {
                    "name": "notes",
                    "table": "PAR_SalesOrderNote",
                    "parentReference": "order",
                    "fields": ["text"],
                    "lineKeys": ["text"],
                }
            ],
            "lineExtensions": [{"name": "lines", "fields": ["note"]}],
        },
        "scriptExtension": {
            "kind": "scriptExtension",
            "name": "PAR_SalesOrderScriptCus",
            "script": "PAR_SalesOrderScript",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer script",
            "code": "export function validateDelete() { return true; }",
        },
        "functionExtension": {
            "kind": "functionExtension",
            "name": "PAR_PostOrderCus",
            "function": "PAR_PostOrder",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer function",
            "code": "export default function wrap(args, next) { const result = next(args); return { ...result, layer: 'CUS' }; }",
        },
        "viewExtension": {
            "kind": "viewExtension",
            "name": "PAR_SalesOrderViewCus",
            "view": "PAR_SalesOrderView",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer view",
            "joins": [
                {
                    "type": "inner",
                    "table": "PAR_SalesOrderLine",
                    "alias": "l",
                    "on": [{"left": "o.id", "right": "l.order"}],
                }
            ],
            "columns": [{"name": "paid", "expression": {"type": "field", "ref": "o.paid"}}],
            "filters": [{"ref": "o.paid", "operator": "eq", "value": False}],
            "orderBy": [{"column": "code", "direction": "desc"}],
            "columnOverrides": [{"column": "code", "label": "เลขที่"}],
        },
        "chartExtension": {
            "kind": "chartExtension",
            "name": "PAR_SalesByStatusCus",
            "chart": "PAR_SalesByStatus",
            "app": "Sales",
            "model": "SalesCus",
            "layer": "CUS",
            "label": "Customer chart",
            "measures": [{"field": "orders", "label": "Orders"}],
            "legend": False,
            "stacked": True,
            "measureOverrides": [{"field": "qty", "label": "จำนวน", "color": "#993333"}],
        },
    }
    invalid = {
        "missing-required-table-fields": {"kind": "table", "name": "PAR_Broken"},
        "unknown-kind": {"kind": "reportExtension", "name": "PAR_NoSuchKind"},
        "extra-property": {"kind": "app", "name": "Sales", "unexpected": True},
        "invalid-name": {"kind": "app", "name": "1Sales"},
        "enum-value-not-integer": {
            "kind": "enum",
            "name": "SalesStatus",
            "values": [{"name": "Open", "value": "0"}],
        },
        "chart-unknown-type": {
            "kind": "chart",
            "name": "PAR_BadChart",
            "type": "radar",
            "view": "PAR_CustomerView",
            "measures": [{"field": "name"}],
        },
    }
    return minimal, full, invalid


def layer_chain() -> list[dict]:
    return [
        {
            "kind": "app",
            "name": "Sales",
            "label": "Sales",
            "models": [
                {"name": "SysCore", "layer": "SYS"},
                {"name": "IsvCore", "layer": "ISV"},
                {"name": "LocCore", "layer": "LOC"},
                {"name": "DevCore", "layer": "DEV"},
                {"name": "CusCore", "layer": "CUS"},
            ],
        },
        {
            "kind": "table",
            "name": "PAR_LayerCustomer",
            "app": "Sales",
            "model": "SysCore",
            "layer": "SYS",
            "fields": [{"name": "name", "type": "string", "mandatory": True}],
        },
        {
            "kind": "tableExtension",
            "name": "PAR_LayerCustomerIsv",
            "table": "PAR_LayerCustomer",
            "app": "Sales",
            "model": "IsvCore",
            "layer": "ISV",
            "fields": [{"name": "taxId", "type": "string"}],
        },
        {
            "kind": "tableExtension",
            "name": "PAR_LayerCustomerLoc",
            "table": "PAR_LayerCustomer",
            "app": "Sales",
            "model": "LocCore",
            "layer": "LOC",
            "fields": [{"name": "branch", "type": "string"}],
        },
        {
            "kind": "tableExtension",
            "name": "PAR_LayerCustomerDev",
            "table": "PAR_LayerCustomer",
            "app": "Sales",
            "model": "DevCore",
            "layer": "DEV",
            "fields": [{"name": "note", "type": "string", "multiline": True}],
        },
        {
            "kind": "tableExtension",
            "name": "PAR_LayerCustomerCus",
            "table": "PAR_LayerCustomer",
            "app": "Sales",
            "model": "CusCore",
            "layer": "CUS",
            "fields": [{"name": "customerRef", "type": "string"}],
        },
    ]


def records_fixture() -> dict:
    return {
        "description": "Synthetic sales document used by later runtime parity checks.",
        "customer": {"name": "Example Retail", "taxId": "0000000000000"},
        "order": {
            "code": "SO-1001",
            "qty": 2,
            "price": 19.5,
            "paid": False,
            "orderDate": "2026-12-21",
            "postedAt": "2026-12-21T03:00:00.000Z",
            "status": 0,
            "customer": 1,
            "secretNote": "synthetic-secret",
        },
        "lines": [{"item": "SKU-1", "qty": 2, "note": "first line"}],
    }


def identity_claims() -> dict:
    return {
        "ownerEmail": "owner@example.test",
        "otherEmail": "other@example.test",
        "access": {
            "issuer": "https://example.cloudflareaccess.test",
            "audience": "formalys-parity-aud",
            "header": "Cf-Access-Jwt-Assertion",
        },
        "oidc": {
            "issuerPath": "/",
            "clientId": "formalys-parity-client",
            "audience": "formalys-parity-client",
        },
        "serviceToken": {"common_name": "parity-service.example.test"},
    }


def product_pending(routes: list[dict], adapters: list[dict], formalys_only: list[dict], tests: list[dict], install: list[dict]) -> dict:
    mapping = []
    for row in tests:
        result = row["Result"]
        mapping.append(
            {
                "package": row["EMU"],
                "file": row["Test file"],
                "case": row["Test case"],
                "referenceResult": result,
                "formalysStatus": "excluded" if result == "skipped" else "pending",
                "reason": (
                    "Legacy backup is excluded: Formalys 1.0.0 is fresh-install only and the historical fixture is absent."
                    if result == "skipped"
                    else "Behavioral mapping waits for the matching Formalys 1.0 runtime."
                ),
            }
        )
    return {
        "productAssertionsPassed": 0,
        "note": "Pending items are listed so later packages can attach evidence. They are not counted as coverage.",
        "install": [
            {
                "kit": row["Kit"],
                "env": row["Env"],
                "mode": row["Mode"],
                "status": "pending",
                "reason": "P2 installer and P1 identity are not in this baseline.",
            }
            for row in install
        ],
        "routes": [
            {
                "method": row["method"],
                "path": row["path"],
                "status": "pending",
                "checks": ["success", "error", "permission"],
                "reason": "Formalys 1.0 route handlers are not implemented in this baseline.",
            }
            for row in routes
        ],
        "adapters": [
            {
                "method": row["Method"],
                "path": row["Emu and Formalys path"],
                "status": "pending",
                "mapping": row["Proposed mapping"],
            }
            for row in adapters
        ],
        "formalysOnly": [
            {
                "method": row["Method"],
                "path": row["Proposed path"],
                "status": "pending",
            }
            for row in formalys_only
        ],
        "artifacts": [
            {
                "kind": kind,
                "status": "pending",
                "checks": [
                    "create",
                    "read",
                    "edit",
                    "delete",
                    "invalid",
                    "permission",
                    "restart",
                    "runtime",
                    "exportImport",
                    "openInEmu",
                ],
            }
            for kind in [
                "app",
                "table",
                "enum",
                "form",
                "menu",
                "privilege",
                "duty",
                "role",
                "translation",
                "dataEntity",
                "script",
                "function",
                "view",
                "chart",
                "report",
                "tableExtension",
                "enumExtension",
                "formExtension",
                "menuExtension",
                "privilegeExtension",
                "dutyExtension",
                "roleExtension",
                "dataEntityExtension",
                "scriptExtension",
                "functionExtension",
                "viewExtension",
                "chartExtension",
            ]
        ],
        "referenceCases": mapping,
        "identityProduct": {
            "status": "pending",
            "reason": "P1 Access/OIDC verification is not implemented. Fixture crypto checks are reference-only.",
            "cases": [
                "expiry",
                "invalidIssuer",
                "invalidAudience",
                "invalidNonce",
                "invalidSignature",
                "serviceToken",
                "replay",
                "keyRotation",
                "loginIdentitySwitch",
                "loopbackEnforcement",
            ],
        },
    }


def main() -> int:
    if not EMU_ROOT.is_dir():
        raise SystemExit(f"Emu reference tree missing: {EMU_ROOT}")
    if not INPUT_ROOT.is_dir():
        raise SystemExit(f"input pack missing: {INPUT_ROOT}")

    ast = extract_ast()
    if not ast["pin"]["pinMatches"]:
        raise SystemExit(f"Emu pin mismatch: {ast['pin']}")

    REFERENCE.mkdir(parents=True, exist_ok=True)
    inputs = REFERENCE / "inputs"
    inputs.mkdir(parents=True, exist_ok=True)
    copied = [
        "API.csv",
        "Adapters.csv",
        "Formalys-only.csv",
        "Install.csv",
        "Tests.csv",
        "Artifacts.csv",
        "EMU-schema.json",
    ]
    hashes = {}
    for name in copied:
        src = INPUT_ROOT / name
        dst = inputs / name
        shutil.copy2(src, dst)
        hashes[name] = sha256(dst)

    schema = json.loads((inputs / "EMU-schema.json").read_text(encoding="utf-8"))
    kinds = kinds_from_schema(schema)
    api = read_csv(inputs / "API.csv")
    adapters = read_csv(inputs / "Adapters.csv")
    formalys_only = read_csv(inputs / "Formalys-only.csv")
    install = read_csv(inputs / "Install.csv")
    tests = read_csv(inputs / "Tests.csv")
    routes = ast["routes"]["items"]

    write_json(
        REFERENCE / "pin.json",
        {
            "formalysTarget": "1.0.0",
            "emu": {
                "version": PINNED_VERSION,
                "commit": PINNED_COMMIT,
                "schemaKinds": 27,
                "routes": 126,
                "referenceTestsPassed": 593,
                "referenceTestsSkipped": 1,
            },
            "inputs": hashes,
            "ast": {
                "routeCount": ast["routes"]["unique"],
                "kindCount": ast["schemas"]["count"],
                "scopedLogin": ast["routes"]["scopedLogin"],
                "fieldTypes": ast["schemas"]["fieldTypes"],
                "layers": ast["schemas"]["layers"],
            },
        },
    )
    write_json(REFERENCE / "routes.json", {"count": len(routes), "items": routes})
    write_json(REFERENCE / "kinds.json", {"count": len(kinds), "items": kinds})
    write_json(
        REFERENCE / "install-matrix.json",
        {
            "count": len(install),
            "rows": install,
            "productStatus": "pending",
        },
    )
    write_json(
        REFERENCE / "tests-baseline.json",
        {
            "count": len(tests),
            "passed": sum(1 for row in tests if row["Result"] == "passed"),
            "skipped": sum(1 for row in tests if row["Result"] == "skipped"),
            "items": tests,
        },
    )
    write_json(REFERENCE / "adapters.json", {"count": len(adapters), "items": adapters})
    write_json(REFERENCE / "formalys-only.json", {"count": len(formalys_only), "items": formalys_only})
    write_json(
        REFERENCE / "product-pending.json",
        product_pending(routes, adapters, formalys_only, tests, install),
    )

    minimal, full, invalid = artifact_fixtures()
    if set(minimal) != {item["kind"] for item in kinds} or set(full) != set(minimal):
        raise SystemExit("fixture kinds do not match the 27 schema kinds")
    for kind, payload in minimal.items():
        write_json(FIXTURES / "artifacts" / "minimal" / f"{kind}.json", payload)
    for kind, payload in full.items():
        write_json(FIXTURES / "artifacts" / "full" / f"{kind}.json", payload)
    for name, payload in invalid.items():
        write_json(FIXTURES / "artifacts" / "invalid" / f"{name}.json", payload)
    write_json(FIXTURES / "layers" / "sys-isv-loc-dev-cus.json", layer_chain())
    write_json(
        FIXTURES / "fields" / "eight-types.json",
        {
            "kind": "table",
            "name": "PAR_EightTypes",
            "fields": [
                {"name": "code", "type": "string"},
                {"name": "qty", "type": "int"},
                {"name": "price", "type": "real"},
                {"name": "paid", "type": "boolean"},
                {"name": "orderDate", "type": "date"},
                {"name": "postedAt", "type": "datetime"},
                {"name": "status", "type": "enum", "enumName": "SalesStatus"},
                {"name": "customer", "type": "reference", "reference": {"table": "PAR_Customer"}},
            ],
        },
    )
    write_json(FIXTURES / "records" / "sales-order.json", records_fixture())
    write_json(FIXTURES / "identity" / "claims.json", identity_claims())
    print(f"wrote baseline under {PARITY}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
