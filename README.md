# Formalys

Formalys 0.4.0 includes an authenticated HTTPS form designer, editable app catalog settings, saved-form records with choice and reference fields, JSON record transfer, scoped app administration, and a separate command-line deployment simulator. Both runtimes are local sandboxes for synthetic data. Use private directories and trusted local files. Neither runtime connects to EMU, and there is no public infrastructure or external deployment target.

## Web studio, records and app administration

Start with the [local web guide](docs/web.md) to create or upgrade a database, issue app-scoped keys and serve the studio on a trusted loopback HTTPS origin. The server embeds the frontend. No Node service is required.

The authenticated UI has three stable menu IDs: `designer` (**Designer**), `records` (**Records**) and `members` (**App Admin**, shown only when `is_admin` is true). All users can read their app's form, catalog, records and recent app history. Records use the currently saved form; its field definitions are locked while rows exist, though title edits remain allowed. Only a `DEV` designer can edit app catalog settings (name, description and menu labels) and save them against the current catalog revision. Conflicting structural, catalog or record saves return `409`.

| Capability | DEV designer | DEV viewer | DEV app-admin | UAT / PROD simulation |
|---|---|---|---|---|
| Read assigned form, catalog, records and recent app history | Yes | Yes | Yes | Yes |
| Change title, field types, order, required status, choices and references | Yes | No | No | No |
| Edit app name, description and menu labels in **Designer** | Yes | No | No | No |
| Save form or catalog changes against the current revision | Yes | No | No | No |
| Create, update and delete saved-form records | Yes | Editor grant required | No | No |
| Export records package | Yes | Yes | Yes | Yes |
| Import records package | Yes | Editor grant required | No | No |
| Manage viewer data-editing access in **App Admin** | No | No | Yes, existing viewers only | No |

The catalog always includes the three stable menu IDs `designer`, `records` and `members` in any order, with unique labels. App name is 1–80 characters, description 0–300 characters and each label 1–40 characters. Clients never supply the app except as package identity. Field kinds are `text`, `number`, `date`, `checkbox`, `choice` and `reference`; choices require 2–30 unique trimmed options of 1–80 characters, and references hold a positive record ID in the same app. Optional blanks are `null`, and references preserve referential integrity on create, update, delete and import.

Export and import use the local `formalys.records.v1` package with at most 100 rows and a serialized package size of at most 24,000 bytes. Export returns no keys or grants. Import appends fresh rows, remaps reference IDs within the package only, requires the same app and exact field schema, and previews with a single-use token bound to actor, app, package and current form revision. No partial writes occur; stale or replayed previews return `409` and invalid packages return `422`. There are no EMU compatibility claims for this local format.

An editor grant applies only to an existing `DEV` viewer of the same app. An app administrator can grant or revoke only data editing; the role conveys no record or design writes, and cannot target self, designers, administrators or foreign apps. Authorization is rechecked on every operation, including active sessions. Reissuing any key resets that user's supplemental privileges and sessions. Each web identity belongs to one app. The server rejects stale saves and stale record writes. The preview shows a form definition only. It does not deploy a package. See the [records and app permissions contract](docs/records.md), [web contract](docs/web-contract.md) and [architecture decisions](docs/architecture.md).

### Upgrade to schema 4 from a stopped web database

Stop all older servers first and make an offline private backup of the database file (and its SQLite journal, if present) in a private directory that stays out of source control. Then start the 0.4.0 server against the existing database. After verifying the origin, instance and `ENV`, opening an existing 0.3.0 web database (schema version 3) upgrades it transactionally to schema 4 and adds catalog and transfer support without changing existing records. Never run older versions on upgraded files. The simulated CLI database stays separate and is not upgraded by the web binary.

## Legacy CLI sandbox

The original DEV tool still accepts simulated actors. Anyone running it can select any role. Its HTTPS name is an identifier, and it has no network listener. The CLI cannot open a web database. Neither database format provides at-rest encryption or protection against a local owner modifying files.

### Run an isolated CLI example

From the repository root, use a stable Rust toolchain supporting edition 2024 and a C compiler for bundled SQLite. Run these commands in Bash. They create a new directory and leave the database there for inspection.

```bash
cargo build --locked
sandbox=$(mktemp -d)
echo "$sandbox"
formalys_demo() {
  "${CARGO_TARGET_DIR:-target}/debug/formalys" "$sandbox/state.db" demo https://demo.test "$@"
}
formalys_demo operator init system
formalys_demo operator create inventory alice
formalys_demo alice grant inventory bob
formalys_demo bob access inventory
for file in examples/v1.json examples/v2.json; do
  token=$(formalys_demo deployer preview inventory "$file") &&
    formalys_demo deployer apply inventory "$file" "$token"
done
formalys_demo deployer rollback inventory 2
formalys_demo bob access inventory
formalys_demo auditor audit inventory
```

After rollback, Bob should see member access at revision 3 with package version 1. A new deployment must use version 3 or higher. Editing the file after preview invalidates its token. Preview again after any change. To try a permission denial, run `formalys_demo bob grant inventory eve` and repeat the audit command.

## Verify

```bash
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
python3 scripts/web-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
./scripts/records-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/bench.py "${CARGO_TARGET_DIR:-target}/release/formalys"
```

`scripts/records-smoke.py` is executable and covers saved-form record CRUD, schema locking, app-admin viewer permissions and `DEV`-only write scoping. `python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"` is the executable catalog and transfer check covering catalog menu and settings, choice and reference fields, export/import limits and preview safety, and the schema 4 upgrade path. The Linux benchmark harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

See the [command contract](CONTRACT.md), [architecture decisions](docs/architecture.md) and [EMU feature comparison](docs/parity.md).
