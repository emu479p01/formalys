#!/usr/bin/env bash
# Run the Formalys P13 parity baseline. Reference checks must pass.
# Product assertions stay pending until later packages land.
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$ROOT"

export PARITY_EMU_ROOT="${PARITY_EMU_ROOT:-/home/dbvadmin/doxbev/development/emu-framework}"
export PARITY_INPUT_ROOT="${PARITY_INPUT_ROOT:-/home/dbvadmin/Documents/Formalys-EMU-20261221}"
export PYTHONPATH="$ROOT/tests/parity${PYTHONPATH:+:$PYTHONPATH}"

python3 -m unittest discover -s tests/parity -p 'test_*.py' -v
