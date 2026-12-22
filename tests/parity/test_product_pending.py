"""Product assertions are listed and must not be reported as passing."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from harness import (
    FORMALYS_ONLY_COUNT,
    INSTALL_COUNT,
    KIND_COUNT,
    REFERENCE_DIR,
    REFERENCE_PASSED,
    REFERENCE_SKIPPED,
    ROUTE_COUNT,
    load_json,
)


class ProductPendingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.pending = load_json(REFERENCE_DIR / "product-pending.json")

    def test_no_product_assertion_is_marked_passed(self) -> None:
        self.assertEqual(self.pending["productAssertionsPassed"], 0)
        for row in self.pending["install"]:
            self.assertEqual(row["status"], "pending")
        for row in self.pending["routes"]:
            self.assertEqual(row["status"], "pending")
        for row in self.pending["adapters"]:
            self.assertEqual(row["status"], "pending")
        for row in self.pending["formalysOnly"]:
            self.assertEqual(row["status"], "pending")
        for row in self.pending["artifacts"]:
            self.assertEqual(row["status"], "pending")
        self.assertEqual(self.pending["identityProduct"]["status"], "pending")

    def test_pending_lists_cover_install_routes_artifacts_and_mappings(self) -> None:
        self.assertEqual(len(self.pending["install"]), INSTALL_COUNT)
        self.assertEqual(len(self.pending["routes"]), ROUTE_COUNT)
        self.assertEqual(len(self.pending["adapters"]), ROUTE_COUNT)
        self.assertEqual(len(self.pending["formalysOnly"]), FORMALYS_ONLY_COUNT)
        self.assertEqual(len(self.pending["artifacts"]), KIND_COUNT)
        cases = self.pending["referenceCases"]
        self.assertEqual(len(cases), REFERENCE_PASSED + REFERENCE_SKIPPED)
        pending_cases = [row for row in cases if row["formalysStatus"] == "pending"]
        excluded = [row for row in cases if row["formalysStatus"] == "excluded"]
        self.assertEqual(len(pending_cases), REFERENCE_PASSED)
        self.assertEqual(len(excluded), REFERENCE_SKIPPED)
        self.assertTrue(all(row["referenceResult"] == "passed" for row in pending_cases))
        login = [row for row in self.pending["routes"] if row["method"] == "POST" and row["path"] == "/api/login"]
        self.assertEqual(len(login), 1)
        health = [row for row in self.pending["routes"] if row["path"] == "/api/health"]
        self.assertEqual(len(health), 1)

    def test_pending_product_cases_are_not_executed_as_formalys_success(self) -> None:
        """Guard against fake coverage: this baseline never calls a 1.0 product API."""
        self.assertNotIn("passed", {row["status"] for row in self.pending["routes"]})
        self.assertGreater(len(self.pending["referenceCases"]), 0)
