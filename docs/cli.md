# Legacy CLI sandbox

The original DEV tool still accepts simulated actors. Anyone running it can select any role. Its HTTPS name is an identifier, and it has no network listener. The CLI cannot open a web database. Neither database format provides at-rest encryption or protection against a local owner modifying files.

The CLI is the study baseline in [parity-0.1.md](parity-0.1.md) and the command surface in [CONTRACT.md](../CONTRACT.md). For the web studio and its operator commands, see [web.md](web.md).

## Run an isolated CLI example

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

The CLI database is separate from the web database. The web binary does not upgrade it.
