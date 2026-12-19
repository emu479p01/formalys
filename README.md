# Formalys

Formalys 0.3.0 includes an authenticated HTTPS form designer, saved-form records with scoped app administration, and a separate command-line deployment simulator. Both runtimes are local sandboxes for synthetic data. Use private directories and trusted local files. Neither runtime connects to EMU, and there is no public infrastructure or external deployment target.

## Web studio, records and app administration

Start with the [local web guide](docs/web.md) to create or upgrade a database, issue app-scoped keys and serve the studio on a trusted loopback HTTPS origin. The server embeds the frontend. No Node service is required.

The authenticated UI has three tabs: **Designer**, **Records** and **App Admin**. All users can read their app's form and records. Records use the currently saved form; its field definitions are locked while rows exist, though title edits remain allowed. Conflicting structural changes return `409`.

| Capability | DEV designer | DEV viewer | DEV app-admin | UAT / PROD simulation |
|---|---|---|---|---|
| Read assigned form, records and recent app history | Yes | Yes | Yes | Yes |
| Change title, field types, order and required status | Yes | No | No | No |
| Save against the current revision | Yes | No | No | No |
| Create, update and delete saved-form records | Yes | Editor grant required | No | No |
| Manage viewer data-editing access in **App Admin** | No | No | Yes, existing viewers only | No |

An editor grant applies only to an existing `DEV` viewer of the same app. An app administrator can grant or revoke only data editing; the role conveys no record or design writes, and cannot target self, designers, administrators or foreign apps. Authorization is rechecked on every operation, including active sessions. Reissuing any key resets that user's supplemental privileges and sessions. Each web identity belongs to one app. The server rejects stale saves and stale record writes. The preview shows a form definition only. It does not deploy a package. See the [records and app permissions contract](docs/records.md), [web contract](docs/web-contract.md) and [architecture decisions](docs/architecture.md).

### Upgrade from a stopped 0.2.0 web database

Stop all older servers first and make an offline private backup of the database file (and its SQLite journal, if present) in a private directory that stays out of source control. Then start the 0.3.0 server against the existing database. After verifying the origin, instance and `ENV`, opening a 0.2 web database upgrades it transactionally. Never run older versions on upgraded files. The simulated CLI database stays separate and is not upgraded by the web binary.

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
python3 scripts/bench.py "${CARGO_TARGET_DIR:-target}/release/formalys"
```

`scripts/records-smoke.py` is executable and covers saved-form record CRUD, schema locking, app-admin viewer permissions and `DEV`-only write scoping. The Linux benchmark harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

See the [command contract](CONTRACT.md), [architecture decisions](docs/architecture.md) and [EMU feature comparison](docs/parity.md).
