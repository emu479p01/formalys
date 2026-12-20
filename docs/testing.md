# Testing and verification

Run these from the repository root. They use synthetic data and temporary directories only.

```bash
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
python3 scripts/web-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
./scripts/records-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
./scripts/history-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/report-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/views-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/csv-import-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/members-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/designer-evolve-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/field-ids-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
# Build v0.17.0 in a separate checkout and pass its binary for the upgrade fixture.
python3 scripts/shared-cores-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web" /path/to/v0.17.0/formalys-web
python3 scripts/my-access-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/my-sessions-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/sso-preflight-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"
scripts/test-recovery.sh "${CARGO_TARGET_DIR:-target}/release/formalys-web"
python3 scripts/bench.py "${CARGO_TARGET_DIR:-target}/release/formalys"
```

## What the checks cover

- `scripts/records-smoke.py` is executable and covers saved-form record CRUD, schema locking, app-admin viewer permissions and `DEV`-only write scoping.
- `python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"` is the executable catalog and transfer check covering catalog menu and settings, choice and reference fields, export/import limits and preview safety, and the schema 4 upgrade path.
- `./scripts/history-smoke.py` is the executable form history check for paged history, revision reads, restore success and conflicts, permission denials and the schema 5 seed.
- `scripts/report-smoke.py` checks the record report and its CSV export over loopback HTTPS, including limits, guards, the CSV formula guard and value-free audit.
- `scripts/views-smoke.py` checks 0.13 saved views over loopback HTTPS: create, list and apply, permissions, `409`, `422` and `404` refusals, the view limit, the valid flag, value-free audit, and the upgrade from a schema 5 database.
- `scripts/csv-import-smoke.py` checks 0.14 CSV record import over loopback HTTPS: round-trip re-import from `GET /api/report.csv`, two-step preview and atomic append-only apply preserving existing records, `403` permissions, `409` token replay and JSON/CSV cross-replay separation, `413`/`422` size, row and validation refusals, and value-free audit.
- `python3 scripts/members-smoke.py` checks 0.15 App Admin viewer lifecycle over loopback HTTPS: create viewers with and without editor access, duplicate username and 50-member cap refusals, rotate and remove with immediate session invalidation, authorization boundaries, `422` on bad usernames, and `member.create` / `member.rotate_key` / `member.remove` audit entries that never contain issued keys.
- `scripts/designer-evolve-smoke.py` checks 0.16 compatible form changes over loopback HTTPS: accepted renames, required-to-optional, appended choice options and optional fields, `409` refusals for removed, reordered, changed or newly required fields and choice edits with records unchanged, null-padded old rows in records, report and CSV, a new record using the new fields, a saved view that stays valid, and a refused restore of a shorter revision.
- `python3 scripts/my-access-smoke.py` checks 0.25 read-only session access inspection (`GET /api/my-access`) over loopback HTTPS across roles, environments and unbound/layered apps, with zero audit rows and zero sensitive fields.
- `python3 scripts/my-sessions-smoke.py` checks 0.26 self-service session management (`GET /api/my-sessions` and `POST /api/my-sessions/sign-out-others`) over loopback HTTPS across roles and environments, multi-session sign-out preserving the current session and other accounts without rotating access keys, expired-session exclusion, zero audit rows on `GET` and `422`, `sessions.revoke_others` audit with `target: null`, and strict guard/body refusals.
- `scripts/test-recovery.sh BINARY` checks `verify-backup` and `recover` using the repository launcher and the supplied `formalys-web` binary staged in a private temporary directory. It uses only temporary synthetic databases.
- The Linux benchmark harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

Other scripts in `scripts/` (for example `test-home.sh`, `test-compose.sh`, `public-origin-smoke.py`, `sso-preflight-smoke.py`, `sso-links-smoke.py` and the 0.19 to 0.22 portable core, impact and provenance suites) cover the kits and later features. Their results for each release are recorded in [CHANGELOG.md](../CHANGELOG.md).

## Update tests (0.31)

Run `scripts/test-updates.sh KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz TEST_PRIVKEY.pem` on a Linux x86-64 host with Python 3, OpenSSL, curl and the usual Home kit tools. The suite creates private temporary state and synthetic records, exercises offline updates, rollback and recovery, and signs malformed fixtures with the disposable key.

CI must generate a disposable Ed25519 key pair, build kit A with `--test-key` using its public key, and provide a higher-version healthy signed bundle B and a still higher-version signed bundle whose executable exits immediately. Both bundles must use the same test key and the frozen update manifest and archive format. Pass the private key as the fourth argument; keep it out of logs and published artifacts. The suite does not use the production signing key.

## Browser updates (0.32)

Run `python3 scripts/ui-updates-smoke.py KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz` with the same disposable test-signed Home kit and signed bundles used by `test-updates.sh`. It creates a separate temporary instance and uses its CA for HTTPS. It exercises grant and scope checks, upload idempotency, apply and rollback, recovery, record preservation and audit inspection. The test stops the instance on exit.

CI also runs a separate `compose-live` job using Docker Compose and disposable test fixtures. It starts the Compose kit, stages a signed bundle over stdin, applies it while stopped, starts it again and removes its volume. This job is currently non-blocking; its result is reported in the job summary.
