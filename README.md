# Formalys

[Formalys vs EmuFramework — coverage, gaps and verification](docs/parity.md)

Formalys 0.30.0 lets one server run several instances, for example DEV, UAT and PROD, side by side. Each instance has its own origin, listen port, state directory, keys, backups and tunnel. `FORMALYS_INSTANCE` (default `home`) and `FORMALYS_ENV` (`DEV`, `UAT` or `PROD`, default `DEV`) are read at `init`, stored with the origin settings and cannot be changed later. The launcher uses `$HOME/.local/share/formalys-<instance>` for an instance other than `home`, and the Compose kit takes its project name from `FORMALYS_PROJECT`, so each copy of the kit keeps its own volume. The web binary has no code change in 0.30, and the schema stays 10. Setup steps and a worked example are in [public access](docs/public-access.md#several-instances-on-one-server-0300). Still a DEV sandbox with synthetic data.

Formalys 0.29.0 lets the Home instance sit behind a public name. `ORIGIN` may now be any lowercase DNS name with an optional port, and `.test` still works. Port `443` is refused, so write the origin without a port. `formalys-web serve CERT KEY --listen ADDR:PORT` binds a chosen TLS address, and `formalys-web serve-proxy` serves plain HTTP on loopback for a proxy on the same host. `origin-move NEW_ORIGIN` changes a stopped instance's origin and revokes all sessions while keys stay valid. The Home launcher and the Compose kit read `FORMALYS_ORIGIN`, `FORMALYS_MODE` (`tls` or `proxy`) and `FORMALYS_LISTEN` at init and store them, and the Compose kit has an optional Cloudflare Tunnel profile. Host and Origin are still matched exactly, and forwarding headers are never trusted. Web schema stays 10 with no migration. This is still a DEV sandbox: anyone who reaches a public URL reaches the sign-in page, so put Cloudflare Access or Tailscale ACLs in front of it and keep to synthetic data. See [public access recipes](docs/public-access.md).

Formalys 0.28.0 adds operator-only **SSO account links** (F-001 phase 2). `formalys-web sso-link-apply` stores links from a `formalys.sso-mapping-plan.v1` plan, all or nothing, only for rows that pass the preflight checks and the two link checks. `sso-link-list` shows redacted links, and `sso-link-revoke` removes one. Every change is audited. My access shows a read-only **Corporate sign-in** row. There is **no SSO login yet**, and the web schema moves to 10. See [SSO account links](docs/sso-links.md).

Formalys 0.27.0 adds an offline, operator-only, strictly read-only **`sso-preflight`** CLI check (F-001 phase 1). `formalys-web sso-preflight DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json` validates a `formalys.sso-mapping-plan.v1` plan against an existing schema 9 database and reports, in redacted JSON, which planned external identity mappings are ready and which would fail (duplicates, unknown or moved accounts, role mismatches). It never links accounts, changes login, makes network calls or writes to the database, and live SSO remains open. See [SSO mapping preflight](docs/sso-preflight.md) and the synthetic [valid mapping plan](examples/sso-mapping-plan-valid.json).

Formalys 0.26 adds self-service **Active sessions** management inside **My access** for all signed-in roles across `DEV`, `UAT` and `PROD`. `GET /api/my-sessions` reports your current session's expiry and the count of other active sessions (`GET /api/my-access` remains read-only and unchanged), and an explicit confirmed `POST /api/my-sessions/sign-out-others` revokes only other active sessions for your account while preserving your current session, other accounts and unsaved studio drafts. Browser tabs sharing the same `__Host-formalys` cookie share the current session, and signing out other sessions does not rotate your login access key. Web schema stays 9 with no database migration or new grants. See [active sessions in My access](docs/web.md#active-sessions-in-my-access-026) and the [0.26 web contract](docs/web-contract.md#026-my-sessions).

Formalys 0.25 adds **My access** in the studio header. Check your current app, environment, role and effective permissions without leaving your draft. The [read-only panel](docs/web.md#my-access-panel-025) shows existing access and cannot grant permissions.

Formalys 0.24 adds a read-only **Saved label overrides** inventory in the Designer for bound apps (`GET /api/layer-label-overrides?layer=L`). In one scoped read per selected layer—with zero higher-layer disclosure and no per-field N+1 requests—it lists saved local field label overrides on that layer (including redundant explicit overrides, while excluding owner definitions and options-only patches) with their current and inherited labels, source layer, stable field ID and owner, and links each item straight into **Layer history** without losing unsaved draft edits. It uses the same designer role, session scope and revision checks as field provenance, writes nothing (zero audit rows), offers no bulk writes, keeps schema 9 and adds no new permissions or grants. See [saved label overrides inventory](docs/shared-form-cores.md#saved-label-overrides-inventory).

Formalys 0.23 lets an authorized `DEV` layer editor restore a lower-layer field's inherited label from **Layer history** in the Designer. `GET /api/field-provenance` reports `inherited_label` without hidden-layer disclosure, **Use inherited label** stages the revert in the draft only, and saving sends `inherit_labels` on `POST /api/form?layer=L` to clear that layer's label override while preserving appended choice options, other patches, higher layers, stable field IDs and records so future lower-layer renames and core upgrades propagate. It uses existing save, conflict and audit checks, keeps schema 9 and adds no new permissions or grants. See [restore an inherited field label](docs/shared-form-cores.md#restore-an-inherited-field-label).

Formalys 0.22 adds **Layer history** in the Designer for a saved field of a bound app: a read-only panel, backed by `GET /api/field-provenance`, that shows how the field was defined and changed through the layers and its effective options with their origin layer. It shows only the saved state through the selected layer, keeps schema 9 and writes nothing. See [shared form cores](docs/shared-form-cores.md#field-layer-history).

Formalys 0.21 adds `core-change-impact`, a read-only operator command for one DEV instance. It summarizes, for every app bound to a core, whether moving it to a target version is safe, blocked or unchanged, with counts and blocker categories and no record values. It applies nothing; move one app at a time with `core-change-preview` and `core-change-apply`. See [impact summary across apps](docs/portable-cores.md#impact-summary-across-apps).

Formalys 0.20 lets a DEV Designer assess moving the app to any installed core
version, upgrade or rollback, before the operator applies it. The assessment
lists every blocker with counts and the local layers involved, and gives the
same verdict as `core-change-preview`. It is read only and keeps schema 9. See
[the Designer impact assessment](docs/portable-cores.md#designer-impact-assessment).

Formalys 0.19 moved ISV cores between installations and previewed the impact
before a single-use token applies a change. See
[portable ISV cores](docs/portable-cores.md). Before the schema 9 upgrade,
take a stopped backup using the 0.18 kit.

Formalys 0.18 added [shared form cores and app layers](docs/shared-form-cores.md).
Multiple apps in one instance can use the same versioned ISV core while keeping
their own LOC, DEV and CUS changes and app data. Before the schema 8 upgrade,
take a stopped backup using the kit for your current version.

Formalys 0.17 added [stable field IDs](docs/stable-field-ids.md) for records,
form history and saved views.

Formalys 0.16.0 lets a `DEV` designer save compatible form changes while records exist: rename fields, make required fields optional, append choice options and append optional fields. Stored rows read back with null in the new columns. Incompatible changes still return `409`. Web schema stays 6 with no database migration. Formalys 0.15.0 adds DEV App Admin viewer lifecycle in the **App Admin** tab (`POST /api/members/manage`: create a viewer with a one-time access key, rotate a viewer key and remove a viewer), keeping web schema 6 without a database migration. Formalys 0.14.0 adds CSV record import per app (`POST /api/import-csv`): a two-step preview and atomic append-only apply in the Records transfer panel, also on schema 6. Formalys 0.13.0 adds saved views per app: a named search, sort and value filter that you apply from the **Views** select in Records. A `DEV` designer saves and deletes them (`GET /api/views` and `POST /api/views`), and they are stored on schema 6. Formalys 0.12.0 adds a value filter to the Records list, the record report and its CSV export: click an option, Yes, No or Blank in the report summary to filter by that value (`field` with `value` or `blank` on `GET /api/records`, `GET /api/report`, `GET /api/report.csv` and `GET /api/report/summary`). Formalys 0.11 adds column sorting to the Records list, the record report and its CSV export (`sort` and `dir` on `GET /api/records`, `GET /api/report` and `GET /api/report.csv`), and keeps the 0.10.0 summary charts for choice and checkbox fields in the record report (`GET /api/report/summary`, shown above the table from the same **Report** button), building on 0.9.0 CSV export of record reports (`GET /api/report.csv`, from the report's **Download CSV** button), 0.8.0 printable record reports in the Records tab (`GET /api/report`, with in-page print and no new storage), 0.7.0 offline Home backup verification and recovery (`verify-backup` and `recover`), the 0.6.0 Docker Compose kit, 0.5 per-app form history with designer-only restore, and the 0.4.0 feature set: an authenticated HTTPS form designer, editable app catalog settings, saved-form records with choice and reference fields, JSON record transfer, scoped app administration, and a separate command-line deployment simulator. Both runtimes are local sandboxes for synthetic data. Use private directories and trusted local files. Neither runtime connects to EMU, and there is no public infrastructure or external deployment target.

## Docker Compose kit

An optional Docker Compose kit runs the Home instance on Linux x86_64 with rootful Docker. The service uses host networking, listens on `127.0.0.1:18443` unless `FORMALYS_LISTEN` says otherwise, and keeps its state in the named volume `formalys-home_state` (the volume name follows `FORMALYS_PROJECT`, which defaults to `formalys-home`). Read the [Compose quickstart and operations guide](deploy/compose/README.md) (Thai) for setup, SSH access, the CA certificate, backup, verification, recovery, restore and upgrades. The native launcher in [deploy/home](deploy/home/README.md) keeps separate state and supports the same offline `verify-backup` and `recover` commands.

### Build the Compose kit

Requirements: a stable Rust toolchain, a Linux x86_64 host, and the repository scripts. Run from the repository root:

```bash
# Install musl-tools and binutils on the Linux amd64 build host first.
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
scripts/package-compose.sh "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/formalys-web" 0.30.0 dist
# Requires a local rootful Docker Engine with Compose v2 and port 18443 free.
scripts/test-compose.sh dist/formalys-compose-0.30.0-linux-x86_64.tar.gz
```

`package-compose.sh BINARY VERSION OUTPUT_DIR` assembles the flat folder `formalys-compose-0.30.0-linux-x86_64` from `formalys-web` and the Compose sources; `test-compose.sh ARCHIVE` checks the package. Do not commit built binaries or state to git.

Then start the service from the packaged folder, always with the same project name:

```bash
tar -xzf dist/formalys-compose-0.30.0-linux-x86_64.tar.gz -C dist
cd dist/formalys-compose-0.30.0-linux-x86_64
docker compose -p formalys-home up -d --build --wait
```

### Home offline backup verification and recovery (0.7.0)

Both the native launcher and the Compose entrypoint support offline verification and recovery of trusted stopped backups (`backup` itself is unchanged):

```bash
# Native launcher (after ./formalys-home stop)
./formalys-home verify-backup formalys-20261219T060000Z
./formalys-home recover formalys-20261219T060000Z

# Docker Compose (after docker compose -p formalys-home stop formalys)
docker compose -p formalys-home run --rm --no-deps formalys verify-backup formalys-20261219T060000Z
docker compose -p formalys-home run --rm --no-deps formalys recover formalys-20261219T060000Z
```

- **Trusted stopped backups only**: requires an already initialized, stopped Home instance (launcher lock held, no active server or listener on the configured Home address, by default `127.0.0.1:18443`) and synthetic private state. `NAME` must be the backup directory basename only (`formalys-YYYYMMDDTHHMMSSZ` with an optional `-<digits>` suffix). Symlinks, path traversal, non-regular files, unexpected files, SQLite sidecars (`-wal`, `-shm`, `-journal`), databases whose schema does not match the sibling `formalys-web` binary (9 for 0.19 through 0.26, 6 for 0.13 through 0.16), corrupt databases, and form/history mismatches are rejected.
- **Current key and Home identity check**: `verify-backup` inspects a private scratch copy using embedded Python 3 stdlib (`PRAGMA integrity_check`, `PRAGMA foreign_key_check`, the schema version and tables of a reference database created by the sibling binary, including `saved_views` from schema 6, form history match, the stored Home `DEV` origin identity (by default `https://formalys.test:18443`), and `alice` designer `inventory` key digest match against the current local key file). Neither the source backup nor the live database is modified, and no secrets or raw database details are logged.
- **No automatic activation**: `recover` runs the same checks and writes a new `0600` database only to `$FORMALYS_HOME/recovered/NAME/formalys.db` inside private `0700` directories (refusing to overwrite existing output). It clears `sessions` and `import_previews` in the recovered copy only, while retaining `records`, `events`, grants/principals, forms, catalogs, `form_history` and `saved_views`. It never swaps the live database automatically; activation is a manual offline step (see [deploy/home/README.md](deploy/home/README.md) and [deploy/compose/README.md](deploy/compose/README.md)).
- **Restored roles and grants risks**: activating a recovered copy restores principals, key digests and viewer editor/app-admin grants from the backup point in time. Any keys, app-admin privileges or viewer editor grants revoked or downgraded after that backup will work again once activated (sessions are cleared, so users must sign in again). Review and revoke or reissue affected keys immediately after manual activation. TLS certificates and key files are not recovered from database backups.

## Public access

The Home instance listens on loopback by default. [Public access recipes](docs/public-access.md) describe a Cloudflare Tunnel, Tailscale Serve, a Caddy reverse proxy, direct HTTPS on a LAN address, and the offline `move-origin` command for changing an existing instance's public name.

## Web studio, records and app administration

Start with the [local web guide](docs/web.md) to create or upgrade a database, issue app-scoped keys and serve the studio on a trusted HTTPS origin. The default origin is loopback; see [public access](docs/public-access.md) for other routes. The server embeds the frontend. No Node service is required.

The authenticated UI has three stable menu IDs: `designer` (**Designer**), `records` (**Records**) and `members` (**App Admin**, shown only when `is_admin` is true). All users can read their app's form, catalog, records and recent app history. Records use the currently saved form. While rows exist, a save may rename fields, make required fields optional, append choice options and append optional fields; removing, reordering, changing a kind, making a field required or changing existing choice options returns `409`. Only a `DEV` designer can edit app catalog settings (name, description and menu labels) and save them against the current catalog revision. Conflicting structural, catalog or record saves return `409`. Designers of an app can read its saved form history; a `DEV` designer can restore an earlier revision as a new revision. See [form history and restore](#form-history-and-restore-schema-5).

| Capability | DEV designer | DEV viewer | DEV app-admin | UAT / PROD simulation |
|---|---|---|---|---|
| Read assigned form, catalog, records and recent app history | Yes | Yes | Yes | Yes |
| Change title, field types, order, required status, choices and references | Yes | No | No | No |
| Edit app name, description and menu labels in **Designer** | Yes | No | No | No |
| Save form or catalog changes against the current revision | Yes | No | No | No |
| Create, update and delete saved-form records | Yes | Editor grant required | No | No |
| Open a printable record report of the applied search (0.8) | Yes | Yes | Yes | Yes |
| Download the record report as CSV (0.9) | Yes | Yes | Yes | Yes |
| See the record summary charts in the report (0.10) | Yes | Yes | Yes | Yes |
| Sort records by column (0.11) | Yes | Yes | Yes | Yes |
| Filter records by a choice or Yes/No value (0.12) | Yes | Yes | Yes | Yes |
| Export records package | Yes | Yes | Yes | Yes |
| Import records package | Yes | Editor grant required | No | No |
| Import records from CSV (0.14) | Yes | Editor grant required | No | No |
| Manage viewer data-editing access in **App Admin** | No | No | Yes, existing viewers only | No |
| Create, rotate key or remove viewers in **App Admin** (0.15) | No | No | Yes, `DEV` only | No |
| Read form history list and saved revisions | Yes | No | No | Designers only |
| Restore an earlier saved form as a new revision | Yes | No | No | No |
| Apply a saved view in Records (0.13) | Yes | Yes | Yes | Yes |
| Save or delete a saved view in Records (0.13) | Yes | No | No | No |
| Inspect session access, active sessions and sign out other sessions in **My access** (0.25–0.26) | Yes | Yes | Yes | Yes |

The catalog always includes the three stable menu IDs `designer`, `records` and `members` in any order, with unique labels. App name is 1–80 characters, description 0–300 characters and each label 1–40 characters. Clients never supply the app except as package identity. Field kinds are `text`, `number`, `date`, `checkbox`, `choice` and `reference`; choices require 2–30 unique trimmed options of 1–80 characters, and references hold a positive record ID in the same app. Optional blanks are `null`, and references preserve referential integrity on create, update, delete and import.

Export and import use the local `formalys.records.v1` package with at most 100 rows and a serialized package size of at most 24,000 bytes. Export returns no keys or grants. Import appends fresh rows, remaps reference IDs within the package only, requires the same app and exact field schema, and previews with a single-use token bound to actor, app, package and current form revision. From 0.14, `DEV` data writers can also import records from an RFC 4180 CSV file (`POST /api/import-csv`, up to 100 data rows and 24,000 bytes) whose headers match the saved form fields (with an optional ignored leading `ID` column so 0.9 report CSV exports re-import cleanly), using a domain-separated single-use preview token on schema 6 and atomic append-only writes against existing same-app references. No partial writes occur; stale or replayed previews return `409` and invalid packages or CSV batches return `422`. There are no EMU compatibility claims for these local formats.

An editor grant applies only to an existing `DEV` viewer of the same app. An app administrator can grant or revoke only data editing; the role conveys no record or design writes, and cannot target self, designers, administrators or foreign apps. From 0.15, a `DEV` app administrator can also create viewers (with a one-time issued key), rotate a viewer's access key (invalidating active sessions immediately) and remove viewers through `POST /api/members/manage`; designers, other app-admins, `UAT`/`PROD` app-admins and non-administrators cannot use these operations, and the endpoint never targets designers, app-admins or principals in other apps. Authorization is rechecked on every operation, including active sessions. Reissuing any key resets that user's supplemental privileges and sessions. Each web identity belongs to one app. The server rejects stale saves and stale record writes. The preview shows a form definition only. It does not deploy a package. See the [records and app permissions contract](docs/records.md), [web contract](docs/web-contract.md) and [architecture decisions](docs/architecture.md).

### Form history and restore (schema 5)

Every successful form save and every restore appends an immutable snapshot of the app's form as its next revision, recording the actor, the Unix time in seconds and `restored_from` (the source revision, or null). History is never pruned. Designers of the app read it with `GET /api/history`, 20 revisions per page with the newest first, and open one revision with `GET /api/history?revision=N`. A `DEV` designer restores an earlier revision with `POST /api/restore`. That creates a new revision and leaves records and the catalog untouched. Restore follows the same compatible-change rule as saves, checked against the current form: while records exist it may change the title, labels, required to optional and append choice options or optional fields; any incompatible field change returns `409`. The Designer tab lists history, compares a selected revision with the current saved form, and asks for explicit confirmation before restoring. Details are in [web contract](docs/web-contract.md) and [web guide](docs/web.md).

### Saved views (0.13, schema 6)

A saved view is a named search, sort and value filter for the Records list of one app. Choose it from the **Views** select in Records, and pick **All records** to clear it. A `DEV` designer saves the current search, sort and filter with **Save view** and deletes a selected view with **Delete view**. Views are stored per app and listed by `GET /api/views`; `POST /api/views` creates and deletes them. Names are 1–60 characters, unique ignoring case, and an app holds at most 20 views. A view whose stored settings no longer fit the saved form is marked as needs update and cannot be applied. Views are not part of the records package export or import in 0.13. Details are in the [web contract](docs/web-contract.md) and the [web guide](docs/web.md).

### Upgrade to schema 6 from a stopped web database

Stop every older server and make an offline private backup before the first open, as for schema 5 below. Then start the 0.13 or 0.14 server against the existing database (0.14 stays on schema 6 with no migration from 0.13). A schema 5 database upgrades transactionally to schema 6, which adds an empty `saved_views` table. Schema 0, 3 or 4 databases pass through schema 5 to schema 6 in the same way. Records, catalog settings, form history, keys and fields are unchanged. Never run an older version on an upgraded file. To go back, stop the server, restore the backup and start the older binary, as described in the [Home guide](deploy/home/README.md). The simulated CLI database stays separate and is not upgraded by the web binary.

### Upgrade to schema 5 from a stopped web database

Stop every older server and make an offline private backup before the first open. With the launcher kit, `./formalys-home backup` does this for you. Otherwise copy the database file and any SQLite journal or WAL/shared-memory sidecars into a private directory with restrictive permissions that stays out of source control. Then start the 0.5 or newer server (such as 0.12.0) against the existing database. After verifying the origin, instance and `ENV`, opening a web database of schema 0, 3 or 4 upgrades it transactionally to schema 5. The upgrade adds form history and seeds one snapshot of each existing app's current form, with no earlier history invented and no actor recorded. Existing records, catalog settings and issued keys are unchanged. Never run an older version on an upgraded file. To go back, restore the backup with the older binary as described in the [Home guide](deploy/home/README.md). The simulated CLI database stays separate and is not upgraded by the web binary.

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

`scripts/records-smoke.py` is executable and covers saved-form record CRUD, schema locking, app-admin viewer permissions and `DEV`-only write scoping. `python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/release/formalys-web"` is the executable catalog and transfer check covering catalog menu and settings, choice and reference fields, export/import limits and preview safety, and the schema 4 upgrade path. `./scripts/history-smoke.py` is the executable form history check for paged history, revision reads, restore success and conflicts, permission denials and the schema 5 seed. `scripts/report-smoke.py` checks the record report and its CSV export over loopback HTTPS, including limits, guards, the CSV formula guard and value-free audit. `scripts/views-smoke.py` checks 0.13 saved views over loopback HTTPS: create, list and apply, permissions, `409`, `422` and `404` refusals, the view limit, the valid flag, value-free audit, and the upgrade from a schema 5 database. `scripts/csv-import-smoke.py` checks 0.14 CSV record import over loopback HTTPS: round-trip re-import from `GET /api/report.csv`, two-step preview and atomic append-only apply preserving existing records, `403` permissions, `409` token replay and JSON/CSV cross-replay separation, `413`/`422` size, row and validation refusals, and value-free audit. `python3 scripts/members-smoke.py` checks 0.15 App Admin viewer lifecycle over loopback HTTPS: create viewers with and without editor access, duplicate username and 50-member cap refusals, rotate and remove with immediate session invalidation, authorization boundaries, `422` on bad usernames, and `member.create` / `member.rotate_key` / `member.remove` audit entries that never contain issued keys. `scripts/designer-evolve-smoke.py` checks 0.16 compatible form changes over loopback HTTPS: accepted renames, required-to-optional, appended choice options and optional fields, `409` refusals for removed, reordered, changed or newly required fields and choice edits with records unchanged, null-padded old rows in records, report and CSV, a new record using the new fields, a saved view that stays valid, and a refused restore of a shorter revision. `python3 scripts/my-access-smoke.py` checks 0.25 read-only session access inspection (`GET /api/my-access`) over loopback HTTPS across roles, environments and unbound/layered apps, with zero audit rows and zero sensitive fields. `python3 scripts/my-sessions-smoke.py` checks 0.26 self-service session management (`GET /api/my-sessions` and `POST /api/my-sessions/sign-out-others`) over loopback HTTPS across roles and environments, multi-session sign-out preserving the current session and other accounts without rotating access keys, expired-session exclusion, zero audit rows on `GET` and `422`, `sessions.revoke_others` audit with `target: null`, and strict guard/body refusals. `scripts/test-recovery.sh BINARY` checks `verify-backup` and `recover` using the repository launcher and the supplied `formalys-web` binary staged in a private temporary directory. It uses only temporary synthetic databases. The Linux benchmark harness uses three temporary databases. Each trial includes one deliberate rejection. Measurements include process startup and local I/O. They describe this CLI workload only.

See the [command contract](CONTRACT.md), [architecture decisions](docs/architecture.md) and [EMU feature comparison](docs/parity.md).

## License

Formalys is licensed under the [MIT License](LICENSE).
