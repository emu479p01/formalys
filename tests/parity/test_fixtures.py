"""Synthetic fixture checks against the pinned Emu JSON Schema."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from jsonschema import Draft7Validator

from harness import FIELD_TYPES, FIXTURES_DIR, KIND_COUNT, LAYERS, artifact_schema, load_json


def validator() -> Draft7Validator:
    return Draft7Validator(artifact_schema())


class FixtureTests(unittest.TestCase):
    def test_minimal_and_full_fixtures_exist_for_every_kind(self) -> None:
        kinds = [item["kind"] for item in load_json(FIXTURES_DIR.parent / "reference" / "kinds.json")["items"]]
        self.assertEqual(len(kinds), KIND_COUNT)
        for kind in kinds:
            minimal = FIXTURES_DIR / "artifacts" / "minimal" / f"{kind}.json"
            full = FIXTURES_DIR / "artifacts" / "full" / f"{kind}.json"
            self.assertTrue(minimal.is_file(), minimal)
            self.assertTrue(full.is_file(), full)
            self.assertEqual(load_json(minimal)["kind"], kind)
            self.assertEqual(load_json(full)["kind"], kind)

    def test_minimal_fixtures_validate_and_use_only_required_fields(self) -> None:
        check = validator()
        kinds = {item["kind"]: item for item in load_json(FIXTURES_DIR.parent / "reference" / "kinds.json")["items"]}
        for kind, meta in kinds.items():
            payload = load_json(FIXTURES_DIR / "artifacts" / "minimal" / f"{kind}.json")
            errors = sorted(check.iter_errors(payload), key=lambda err: list(err.path))
            self.assertEqual(errors, [], f"{kind} minimal: {[err.message for err in errors]}")
            self.assertEqual(set(payload), set(meta["required"]), kind)

    def test_full_fixtures_validate_and_populate_optional_fields(self) -> None:
        check = validator()
        kinds = {item["kind"]: item for item in load_json(FIXTURES_DIR.parent / "reference" / "kinds.json")["items"]}
        for kind, meta in kinds.items():
            payload = load_json(FIXTURES_DIR / "artifacts" / "full" / f"{kind}.json")
            errors = sorted(check.iter_errors(payload), key=lambda err: list(err.path))
            self.assertEqual(errors, [], f"{kind} full: {[err.message for err in errors]}")
            missing_optional = [name for name in meta["optional"] if name not in payload]
            self.assertEqual(missing_optional, [], f"{kind} full fixture omitted optional fields")

    def test_invalid_fixtures_fail_schema_validation(self) -> None:
        check = validator()
        invalid_dir = FIXTURES_DIR / "artifacts" / "invalid"
        files = sorted(invalid_dir.glob("*.json"))
        self.assertGreaterEqual(len(files), 6)
        for path in files:
            payload = load_json(path)
            errors = list(check.iter_errors(payload))
            self.assertTrue(errors, f"{path.name} unexpectedly validated")

    def test_eight_field_types_are_present(self) -> None:
        table = load_json(FIXTURES_DIR / "fields" / "eight-types.json")
        errors = list(validator().iter_errors(table))
        self.assertEqual(errors, [])
        types = [field["type"] for field in table["fields"]]
        self.assertEqual(types, FIELD_TYPES)
        full_table = load_json(FIXTURES_DIR / "artifacts" / "full" / "table.json")
        full_types = {field["type"] for field in full_table["fields"]}
        self.assertEqual(full_types, set(FIELD_TYPES))

    def test_layer_chain_covers_sys_through_cus(self) -> None:
        chain = load_json(FIXTURES_DIR / "layers" / "sys-isv-loc-dev-cus.json")
        check = validator()
        layers = []
        for artifact in chain:
            errors = list(check.iter_errors(artifact))
            self.assertEqual(errors, [], artifact["name"])
            if artifact["kind"] == "app":
                layers.extend(model["layer"] for model in artifact["models"])
            elif "layer" in artifact:
                layers.append(artifact["layer"])
        self.assertEqual(layers[:5], LAYERS)
        self.assertEqual(set(LAYERS), set(layers))

    def test_record_fixture_is_synthetic(self) -> None:
        record = load_json(FIXTURES_DIR / "records" / "sales-order.json")
        blob = str(record).lower()
        self.assertIn("example retail", blob)
        self.assertNotIn("alice", blob)
        self.assertNotIn("inventory", blob)
        self.assertEqual(record["order"]["code"], "SO-1001")
