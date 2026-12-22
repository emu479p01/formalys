# Parity baseline

This directory holds the Formalys 1.0.0 P13 harness. It pins EmuFramework 1.4.8
at commit `767906e96bc5d60b5a7220867aa6c78f474c66ba` and keeps two result classes
apart:

- **Reference checks** run now. They re-extract 27 artifact schemas and 126
  method/path pairs with the TypeScript AST, including scoped `POST /api/login`.
  They also validate synthetic fixtures, the 18-row install matrix shape, and
  loopback identity fixtures.
- **Product assertions** stay `pending`. Formalys 1.0 routes, installer flows,
  27-kind runtime, package round-trips and the 593 behavioral mappings are listed
  in `reference/product-pending.json`. A pending row is not coverage.

## Run

From the repository root:

```bash
scripts/parity/run.sh
```

Optional environment:

- `PARITY_EMU_ROOT` — EmuFramework tree used as reference data
- `PARITY_INPUT_ROOT` — Formalys-EMU input pack used as reference data
- `PARITY_TYPESCRIPT` — path to `typescript.js` if it is not under the Emu tree

The suite needs Python 3, `jsonschema`, Node, and the TypeScript compiler API
from the pinned Emu tree. It does not start Formalys, Emu, Docker, or a live
identity provider.

Refresh committed inventories after a deliberate pin change:

```bash
python3 scripts/parity/generate_baseline.py
```

## What this baseline does not claim

Install success, SSO ownership, route contracts, artifact runtime and Emu
package compatibility remain pending until the owning packages land. The
legacy `.emubackup` case stays excluded because 1.0.0 is fresh-install only.
