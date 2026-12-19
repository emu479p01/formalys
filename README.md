# Formalys

Formalys 0.1.0 is a local Rust sandbox for trying app membership, package changes and recovery with synthetic data. Each invocation opens one SQLite file. No service, browser, tunnel or running EMU installation is required.

**DEV only.** Anyone running the CLI can select any actor. Use a private directory with trusted local files and fictitious names. The database is unencrypted and its owner can edit the history. The HTTPS name identifies the sandbox and is never contacted. There is no authentication, HTTPS listener, production deployment or EMU import support.

## Run an isolated example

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
python3 scripts/bench.py "${CARGO_TARGET_DIR:-target}/release/formalys"
```

The Linux harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

See the [command contract](CONTRACT.md), [architecture decisions](docs/architecture.md) and [EMU feature comparison](docs/parity.md).
