# Upgrade notes for older versions

This page keeps the upgrade steps for older web database schemas and the offline backup checks from 0.7. For the current upgrade (0.29 to 0.30), see the [README](../README.md#update-to-030). For the kit steps of 0.18 through 0.29, see the "Manual upgrade" sections in [deploy/home/README.md](../deploy/home/README.md) and the upgrade section of [deploy/compose/README.md](../deploy/compose/README.md). Version-by-version changes are in [CHANGELOG.md](../CHANGELOG.md).

General rules for every upgrade that opens an existing database:

- Stop every older server first, and make an offline private backup. With the launcher kit, `./formalys-home backup` does this; otherwise copy the database file and any SQLite journal or WAL/shared-memory sidecars into a private directory with restrictive permissions that stays out of source control.
- Never run an older version on an upgraded file. To go back, stop the server, restore the backup and start the older binary. Anything saved after the backup is lost.
- Keep the backup until the upgraded instance has been checked.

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
