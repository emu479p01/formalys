"""Pinned Emu reference checks. These must pass in the P13 baseline."""

from __future__ import annotations

import hashlib
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from harness import (
    FIELD_TYPES,
    FORMALYS_ONLY_COUNT,
    INPUTS_DIR,
    INSTALL_COUNT,
    KIND_COUNT,
    LAYERS,
    PINNED_COMMIT,
    PINNED_VERSION,
    REFERENCE_DIR,
    REFERENCE_PASSED,
    REFERENCE_SKIPPED,
    ROUTE_COUNT,
    emu_root,
    extract_reference,
    input_root,
    load_csv,
    load_json,
)


def file_sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class ReferencePinTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.pin = load_json(REFERENCE_DIR / "pin.json")
        cls.ast = extract_reference()

    def test_emu_tree_matches_pinned_commit_and_version(self) -> None:
        self.assertTrue(emu_root().is_dir(), f"missing Emu reference tree {emu_root()}")
        self.assertEqual(self.ast["pin"]["commit"], PINNED_COMMIT)
        self.assertEqual(self.ast["pin"]["version"], PINNED_VERSION)
        self.assertTrue(self.ast["pin"]["pinMatches"])
        self.assertEqual(self.pin["emu"]["commit"], PINNED_COMMIT)
        self.assertEqual(self.pin["emu"]["version"], PINNED_VERSION)

    def test_ast_extracts_27_schema_kinds(self) -> None:
        kinds = [item["kind"] for item in self.ast["schemas"]["kinds"]]
        pinned = [item["kind"] for item in load_json(REFERENCE_DIR / "kinds.json")["items"]]
        self.assertEqual(self.ast["schemas"]["count"], KIND_COUNT)
        self.assertEqual(len(kinds), KIND_COUNT)
        self.assertEqual(kinds, pinned)
        self.assertEqual(len(set(kinds)), KIND_COUNT)
        self.assertNotIn("reportExtension", kinds)
        self.assertNotIn("translationExtension", kinds)

    def test_ast_extracts_126_routes_including_scoped_login(self) -> None:
        items = self.ast["routes"]["items"]
        pairs = {(item["method"], item["path"]) for item in items}
        pinned = {(item["method"], item["path"]) for item in load_json(REFERENCE_DIR / "routes.json")["items"]}
        csv_pairs = {(row["Method"], row["Path"]) for row in load_csv(INPUTS_DIR / "API.csv")}
        login = self.ast["routes"]["scopedLogin"]
        self.assertEqual(self.ast["routes"]["unique"], ROUTE_COUNT)
        self.assertEqual(len(pairs), ROUTE_COUNT)
        self.assertEqual(pairs, pinned)
        self.assertEqual(pairs, csv_pairs)
        self.assertIsNotNone(login)
        self.assertEqual(login["method"], "POST")
        self.assertEqual(login["path"], "/api/login")
        self.assertEqual(login["receiver"], "signInScope")
        self.assertEqual(login["source"], "packages/server/src/server.ts")
        self.assertEqual(login["line"], 748)

    def test_ast_field_types_and_layers(self) -> None:
        self.assertEqual(self.ast["schemas"]["fieldTypes"], FIELD_TYPES)
        self.assertEqual(self.ast["schemas"]["layers"], LAYERS)

    def test_input_pack_matches_pinned_hashes(self) -> None:
        pin_inputs = self.pin["inputs"]
        for name, digest in pin_inputs.items():
            pinned = INPUTS_DIR / name
            self.assertTrue(pinned.is_file(), name)
            self.assertEqual(file_sha256(pinned), digest, name)
            external = input_root() / name
            if external.is_file():
                self.assertEqual(file_sha256(external), digest, f"input pack drifted: {name}")

    def test_schema_json_lists_the_same_27_kinds(self) -> None:
        schema = load_json(INPUTS_DIR / "EMU-schema.json")
        kinds = [entry["properties"]["kind"]["const"] for entry in schema["metadataArtifactSchema"]["anyOf"]]
        self.assertEqual(len(kinds), KIND_COUNT)
        self.assertEqual(kinds, [item["kind"] for item in load_json(REFERENCE_DIR / "kinds.json")["items"]])

    def test_adapters_cover_the_same_126_routes(self) -> None:
        adapters = load_csv(INPUTS_DIR / "Adapters.csv")
        api = load_csv(INPUTS_DIR / "API.csv")
        self.assertEqual(len(adapters), ROUTE_COUNT)
        self.assertEqual(
            {(row["Method"], row["Path"]) for row in api},
            {(row["Method"], row["Emu and Formalys path"]) for row in adapters},
        )
        self.assertTrue(all(row["Evidence"] == "pending" for row in adapters))

    def test_formalys_only_list_is_separate(self) -> None:
        extra = load_csv(INPUTS_DIR / "Formalys-only.csv")
        api_paths = {row["Path"] for row in load_csv(INPUTS_DIR / "API.csv")}
        self.assertEqual(len(extra), FORMALYS_ONLY_COUNT)
        for row in extra:
            self.assertNotIn(row["Proposed path"], api_paths)

    def test_install_matrix_has_18_kit_env_mode_rows(self) -> None:
        rows = load_csv(INPUTS_DIR / "Install.csv")
        pinned = load_json(REFERENCE_DIR / "install-matrix.json")
        self.assertEqual(len(rows), INSTALL_COUNT)
        self.assertEqual(pinned["count"], INSTALL_COUNT)
        combos = {(row["Kit"], row["Env"], row["Mode"]) for row in rows}
        expected = {
            (kit, env, mode)
            for kit in ("Home", "Compose")
            for env in ("DEV", "UAT", "PROD")
            for mode in ("local", "access", "oidc")
        }
        self.assertEqual(combos, expected)
        self.assertTrue(all(row["Status"] == "pending" for row in rows))
        self.assertTrue(all("0 apps/forms/rows/demo keys" in row["Business objects"] for row in rows))

    def test_reference_test_baseline_is_593_passed_and_one_excluded_skip(self) -> None:
        rows = load_csv(INPUTS_DIR / "Tests.csv")
        baseline = load_json(REFERENCE_DIR / "tests-baseline.json")
        self.assertEqual(len(rows), REFERENCE_PASSED + REFERENCE_SKIPPED)
        self.assertEqual(baseline["passed"], REFERENCE_PASSED)
        self.assertEqual(baseline["skipped"], REFERENCE_SKIPPED)
        skipped = [row for row in rows if row["Result"] == "skipped"]
        self.assertEqual(len(skipped), 1)
        self.assertIn("legacyBackup.test.ts", skipped[0]["Test file"])
        self.assertTrue(all(row["Result"] in {"passed", "skipped"} for row in rows))
