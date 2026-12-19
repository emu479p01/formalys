# Formalys

Formalys 0.2.0 includes an authenticated HTTPS form designer and a separate command-line deployment simulator. Both are local sandboxes for synthetic data. Use private directories and trusted local files. Neither runtime connects to EMU.

## Web designer

Start with the [local web guide](docs/web.md) to create a fresh web database, issue an app-scoped key and serve the designer on a trusted loopback HTTPS origin. The server embeds the frontend. No Node service is required.

| Capability | DEV designer | DEV viewer | UAT / PROD simulation |
|---|---|---|---|
| Read assigned form and recent app history | Yes | Yes | Yes |
| Change title, field types, order and required status | Yes | No | No |
| Save against the current revision | Yes | No | No |

Each web identity belongs to one app. The server rejects stale saves. The preview shows a form definition only. It does not collect records or deploy a package. See the [API contract](docs/web-contract.md) and [architecture decisions](docs/architecture.md).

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
python3 scripts/bench.py "${CARGO_TARGET_DIR:-target}/release/formalys"
```

The Linux harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

See the [command contract](CONTRACT.md), [architecture decisions](docs/architecture.md) and [EMU feature comparison](docs/parity.md).
