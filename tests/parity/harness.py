"""Shared paths and loaders for the P13 parity baseline."""

from __future__ import annotations

import csv
import json
import os
import subprocess
from pathlib import Path

PARITY_DIR = Path(__file__).resolve().parent
REPO_ROOT = PARITY_DIR.parents[1]
REFERENCE_DIR = PARITY_DIR / "reference"
FIXTURES_DIR = PARITY_DIR / "fixtures"
INPUTS_DIR = REFERENCE_DIR / "inputs"

DEFAULT_EMU_ROOT = Path("/home/dbvadmin/doxbev/development/emu-framework")
DEFAULT_INPUT_ROOT = Path("/home/dbvadmin/Documents/Formalys-EMU-20261221")
PINNED_COMMIT = "767906e96bc5d60b5a7220867aa6c78f474c66ba"
PINNED_VERSION = "1.4.8"
KIND_COUNT = 27
ROUTE_COUNT = 126
INSTALL_COUNT = 18
FORMALYS_ONLY_COUNT = 13
REFERENCE_PASSED = 593
REFERENCE_SKIPPED = 1
FIELD_TYPES = ["string", "int", "real", "boolean", "date", "datetime", "enum", "reference"]
LAYERS = ["SYS", "ISV", "LOC", "DEV", "CUS"]


def emu_root() -> Path:
    return Path(os.environ.get("PARITY_EMU_ROOT", DEFAULT_EMU_ROOT))


def input_root() -> Path:
    return Path(os.environ.get("PARITY_INPUT_ROOT", DEFAULT_INPUT_ROOT))


def load_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def load_csv(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8-sig") as handle:
        return list(csv.DictReader(handle))


def extract_reference() -> dict:
    script = REPO_ROOT / "scripts" / "parity" / "extract_reference.mjs"
    raw = subprocess.check_output(
        ["node", str(script), "--emu-root", str(emu_root())],
        cwd=REPO_ROOT,
        text=True,
    )
    return json.loads(raw)


def artifact_schema() -> dict:
    return load_json(INPUTS_DIR / "EMU-schema.json")["metadataArtifactSchema"]
