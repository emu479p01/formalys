# Upgrade notes

## Moving to 0.32

### Browser updates (0.32)

Install the 0.32 kit or image once on the existing 0.31 state, then select 0.32 with the stopped CLI update procedure below and start it. Installing a kit or image alone does not switch the selected version. Alternatively, use the 0.31 CLI to fetch and apply 0.32, then install the 0.32 kit or image on the same state. Grant update access locally after starting the 0.32 kit. The allowlist starts empty. `update-operator grant USER APP` accepts only a principal whose role is designer in that app, and binds the grant to that principal's current key digest. Reissuing a designer key requires a new grant. Before restoring an older app backup, revoke grants and re-enroll afterward.

```bash
./formalys-home start
./formalys-home update-operator grant alice inventory
./formalys-home update-operator list
```

For Compose, keep the same project and volume:

```bash
docker compose exec formalys /opt/formalys/entrypoint.sh update-operator grant alice inventory
```

A granted designer opens **Instance updates** in the signed-in masthead, checks for a signed release, downloads or uploads a bundle, then confirms Apply or Roll back. Staging leaves the service running. Apply and rollback cause a brief outage; the page keeps the receipt and polls until the running version and outcome are known. Sign in again if the session expired.

The supervisor and the web child still share one Unix user. Web code execution can act through the peer socket or change local state, audit files, backups and executables. Host or volume compromise has the same limit. Separate Unix users and sealed execution are planned for a later version.

Browser rollback works only between releases that advertise update protocol v1. Rolling back to 0.31 uses the stopped CLI: `./formalys-home stop`, `./formalys-home rollback` if 0.31 is the previous healthy version, then `./formalys-home start`. If the 0.32 selection cannot boot, install the 0.31 kit against the same state and start it. Schema-changing CLI rollback still requires `--restore-backup`.

## Signed updates (0.31 and later)

The selected version lives in the data folder, in `releases/<v>/` and `current.json`, not in configuration. Installing a newer kit or image registers its bundled binary but does not switch the current version. For the initial move from 0.30, stop and back up with the old kit, then install and start the 0.31 kit with the existing data. Keep the old kit and backup.

`update-check` reports whether a newer signed release exists. It is advisory and needs network access. Fetch a version, then stop and apply it:

```bash
./formalys-home update-fetch VERSION
./formalys-home stop
./formalys-home update-apply VERSION
./formalys-home start
./formalys-home versions
```

For offline use, replace the first command with `./formalys-home update-fetch --file PATH` or pipe the bundle to `./formalys-home update-fetch --file -`.

For Compose, use the same project and data volume throughout:

```bash
docker compose exec formalys /opt/formalys/entrypoint.sh update-fetch VERSION
docker compose stop
docker compose run --rm formalys update-apply VERSION
docker compose up -d --wait
docker compose exec formalys /opt/formalys/entrypoint.sh versions
```

The switch happens on the next start. If the new version fails its health check, the runner restores the database snapshot taken at apply and starts the previous version. Native `start` exits 3 in that case.

To roll back, stop the instance, run `./formalys-home rollback`, then start it. For Compose use `docker compose run --rm formalys rollback` while stopped, then `docker compose up -d --wait`. Same-schema rollback keeps live data. A schema-changing rollback requires `--restore-backup` and discards records written after the snapshot. The runner cannot roll back to 0.30: reinstall the 0.30 kit and restore a backup.

Releases use Ed25519 signatures. The runner and kit fix the trusted public key; no environment variable or option adds a key. Its ID is `781da968342b1480`; its SHA-256 DER fingerprint is `781da968342b14803b90549c881e38b57b4570c65c771144a52e5b42c10943b8`. Downloads use HTTPS from GitHub Releases of `emu479p01/formalys`; images come from `ghcr.io`. A person who can write files as the service Unix user can tamper with the installation. Signatures protect downloads, not a compromised account.

Each release contains `formalys-web-X.Y.Z-linux-x86_64`, Home and Compose kits with `.sha256` files, `manifest.json`, `manifest.sig`, `SHA256SUMS`, and `formalys-update-X.Y.Z-linux-x86_64.tar.gz` for offline use. The ghcr image is pinned by digest. With the trusted public key and release files in the current directory, verify manually:

```bash
openssl pkeyutl -verify -pubin -inkey 781da968342b1480.pem -rawin -in manifest.json -sigfile manifest.sig
sha256sum -c SHA256SUMS
```

See [release maintenance](releases.md) and the kit guides for details.

## Older versions

For historical kit steps see the [native guide](../deploy/home/README.md) and [Compose guide](../deploy/compose/README.md). Version changes are in the [changelog](../CHANGELOG.md).

## Verify and recover a stopped backup (0.7.0)

Both the native launcher and the Compose entrypoint support offline verification and recovery of trusted stopped backups (`backup` itself is unchanged):

```bash
# Native launcher (after ./formalys-home stop)
./formalys-home verify-backup formalys-20261219T060000Z
./formalys-home recover formalys-20261219T060000Z

# Docker Compose (after docker compose -p formalys-home stop formalys)
docker compose -p formalys-home run --rm --no-deps formalys verify-backup formalys-20261219T060000Z
docker compose -p formalys-home run --rm --no-deps formalys recover formalys-20261219T060000Z
```

- **Trusted stopped backups only**: requires an already initialized, stopped instance (launcher lock held, no active server or listener on the configured address, by default `127.0.0.1:18443`) and synthetic private state. `NAME` must be the backup directory basename only (`formalys-YYYYMMDDTHHMMSSZ` with an optional `-<digits>` suffix). Symlinks, path traversal, non-regular files, unexpected files, SQLite sidecars (`-wal`, `-shm`, `-journal`), databases whose schema does not match the sibling `formalys-web` binary (10 for 0.28 through 0.30, 9 for 0.19 through 0.27, 8 for 0.18, 7 for 0.17, 6 for 0.13 through 0.16), corrupt databases, and form/history mismatches are rejected.
- **Current key and identity check**: `verify-backup` inspects a private scratch copy using embedded Python 3 stdlib (`PRAGMA integrity_check`, `PRAGMA foreign_key_check`, the schema version and tables of a reference database created by the sibling binary, including `saved_views` from schema 6, form history match, the stored origin identity, and the `alice` designer `inventory` key digest match against the current local key file). Neither the source backup nor the live database is modified, and no secrets or raw database details are logged.
- **No automatic activation**: `recover` runs the same checks and writes a new `0600` database only to `$FORMALYS_HOME/recovered/NAME/formalys.db` inside private `0700` directories (refusing to overwrite existing output). It clears `sessions`, `import_previews` and pending core change previews in the recovered copy only, while retaining `records`, `events`, grants/principals, forms, catalogs, `form_history` and `saved_views`. It never swaps the live database automatically. Activation is a manual offline step described in [deploy/home/README.md](../deploy/home/README.md#verify-and-recover-a-stopped-backup-070) and [deploy/compose/README.md](../deploy/compose/README.md).
- **Restored roles and grants risk**: activating a recovered copy restores principals, key digests and viewer editor/app-admin grants from the backup point in time. Any keys, app-admin privileges or viewer editor grants revoked or downgraded after that backup will work again once activated (sessions are cleared, so users must sign in again). Review and revoke or reissue affected keys immediately after manual activation. TLS certificates and key files are not recovered from database backups.

## Upgrade to schema 7 (0.17)

Stop every older server and keep a private offline backup first. A 0.17 server then upgrades a schema 6 database in place, in one transaction, to bind field identities and record values to durable field IDs. No record, form revision, catalog setting, key or grant changes. Keep the backup as the rollback point. Never run 0.16 on the upgraded file. The full rules, including what the upgrade does not promise for earlier form history, are in [stable-field-ids.md](stable-field-ids.md).

Use the 0.16 kit to verify or recover a pre-upgrade schema 6 backup. To recover one with 0.17, first recover it with the 0.16 kit, activate the recovered copy, and then start 0.17 so that it upgrades.

## Upgrade to schema 6 (0.13 and 0.14)

Stop every older server and make an offline private backup first. Then start the 0.13 or 0.14 server against the existing database (0.14 stays on schema 6 with no migration from 0.13). A schema 5 database upgrades transactionally to schema 6, which adds an empty `saved_views` table. Schema 0, 3 or 4 databases pass through schema 5 to schema 6 in the same way. Records, catalog settings, form history, keys and fields are unchanged.

Never run 0.12 or an older version on a file that 0.13 or a later release has opened. To go back, stop the server, restore the backup and start the older binary, as described in the [native guide](../deploy/home/README.md). The simulated CLI database stays separate and is not upgraded by the web binary.

A schema 5 backup, such as one taken with the 0.12 kit, is not accepted by the 0.13 or 0.14 `verify-backup` or `recover`. They fail with `database is not schema version 6`, and nothing is written. Either recover it with the 0.12 kit first and then activate the recovered copy, or start 0.13 or 0.14 directly on the stopped database after a backup of it.

## Upgrade to schema 5 (0.5)

Before opening an existing web database of schema 0, 3 or 4 with the 0.5 server, stop all older servers and make an offline backup. Back up the database file and its SQLite journal, WAL or shared-memory sidecars, if present.

After verifying the origin, instance and `ENV`, opening the database upgrades it transactionally to schema 5. Schema 5 adds form history: it seeds one snapshot of each existing app's current form, with no earlier history invented and no actor recorded, and changes no records, catalog settings, keys or fields. To go back, restore the backup with the older binary. The simulated CLI database stays separate and is not upgraded by the web binary.

A schema 5 backup taken with the 0.12 kit is verified and recovered with the 0.12 kit. Starting 0.13 or later on it then upgrades it to schema 6; the [native guide](../deploy/home/README.md) describes both routes.
