# Upgrade notes

[Documentation index](README.md)

## Contents

- [Moving to 1.13.0](#moving-to-1130)
- [Moving to 1.12.1](#moving-to-1121)
- [Moving to 1.12.0](#moving-to-1120)
- [Moving to 1.11.0](#moving-to-1110)
- [Moving to 1.10.0](#moving-to-1100)
- [Moving to 1.9.1](#moving-to-191)
- [Moving to 1.9.0](#moving-to-190)
- [Moving to 1.8.0](#moving-to-180)
- [Moving to 1.7.0](#moving-to-170)
- [Moving to 1.6.0](#moving-to-160)
- [Moving to 1.5.0](#moving-to-150)
- [Moving to 1.4.0](#moving-to-140)
- [Moving to 1.3.0](#moving-to-130)
- [Moving to 1.0](#moving-to-10)
- [Signed updates (0.31 and later)](#signed-updates-031-and-later)
- [Older versions](#older-versions)
- [Verify and recover a stopped backup (0.7.0)](#verify-and-recover-a-stopped-backup-070)
- [Upgrade to schema 7 (0.17)](#upgrade-to-schema-7-017)
- [Upgrade to schema 6 (0.13 and 0.14)](#upgrade-to-schema-6-013-and-014)
- [Upgrade to schema 5 (0.5)](#upgrade-to-schema-5-05)

## Moving to 1.13.0

1.13.0 keeps schema 11. Update from 1.12.1 in the browser or on the command line; records and settings stay.

- **Translations** that were stored before but had no effect now appear. Look at them in the Designer before you update, and see [Translate an app](translations.md).
- **Deleting a staged version** needs the 1.13.0 image or Home kit on the server once. An update from the browser does not replace it.
- **Imports** stop with "Workspace changed" when the table, data entity or application they write to is removed or replaced meanwhile. Records saved before that stay counted in the message.
- **Reports** whose line tables a person may not read no longer appear in that person's menus. Opening them was refused before.
- **Rollback to 1.12.1** needs no preparation. 1.12.1 does not show application versions or translated labels.

### Replace the Docker image

For an instance that uses a published image. If you build from the kit, use the 1.13.0 Compose kit instead.

1. Create and verify a backup in **Settings → Backups**, and download it. A backup does not contain the encryption keys: export them with [`key-export`](commands.md#backups-and-keys) and keep them apart.
2. In the `.env` of that instance, set the image:

   ```bash
   FORMALYS_IMAGE=ghcr.io/emu479p01/formalys:v1.13.0
   ```

3. Replace the container:

   ```bash
   docker compose pull formalys
   docker compose up -d --no-build --wait formalys
   ```

4. In **Settings → Updates**, select **Check for updates**, **Download release** and **Apply update**. Skip this when the instance already runs 1.13.0.

> [!WARNING]
> Do not run `docker compose down -v`: `-v` deletes the volume with your data. Do not change `FORMALYS_INSTANCE` or `FORMALYS_PROJECT`: the instance would start with a new, empty volume.

An image older than 1.1.1 cannot download a release. See [Images before 1.1.1](../deploy/compose/README.md#images-before-111).

## Moving to 1.12.1

1.12.1 keeps schema 11 and adds no settings to applications. Update from 1.12.0 in the browser or on the command line; records and settings stay.

- **"Workspace changed"** can now also appear when you confirm the removal of an application, or a change of a function that was allowed other encrypted fields since the preview. Look again and confirm.
- **AI proposals** that change a function with encrypted fields and were made before the update must be made again.
- **Rollback to 1.12.0** needs no preparation.

## Moving to 1.12.0

1.12.0 keeps schema 11 and adds no settings to applications. Update from 1.11.0 in the browser or on the command line; records and settings stay.

- **Large changes** are prepared one at a time. A second preview, confirmation or removal waits until the first one is ready.
- **"Workspace changed"** can appear a little more often: when someone publishes a change while yours is being prepared, nothing is stored and you validate again.
- **Scripts:** a word that is not available can now be reported in code where the check overlooked it, after a class or in a class field. The published application keeps running; correct the code before you publish it again.
- **Rollback to 1.11.0** needs no preparation.

## Moving to 1.11.0

1.11.0 keeps schema 11. Update from 1.10.0 in the browser or on the command line; records and settings stay.

- **Programs with a function token:** a `429` can now carry the code `busy` beside `rate_limit`. A program that checks the code must accept both. One that only follows `Retry-After` needs no change.
- **Scripts:** a function listed from `kernel.actions` loads when it is called. A broken one fails at the call and no longer when it is listed. `kernel.actions.get(name)` works as before.
- **Results on forms** are closed by default. Set **Result** of a form button to open it from the start.
- **Rollback to 1.10.0:** first take the result setting out of every form button, in the Designer or with a package. 1.10.0 does not know it, and with one such button left **no application of the instance opens**. Your records stay as they are, and updating to 1.11.0 again opens the applications. 1.10.0 also ignores `Idempotency-Key`, so a repeated call runs again.
- **Packages:** 1.10.0 refuses a package with this setting. Update the receiving instance first.

## Moving to 1.10.0

1.10.0 keeps schema 11 and adds two tables for function tokens. Update from 1.9.1 in the browser or on the command line; records and settings stay.

- **Function buttons on forms** now send `recordId` and `id` of the open record and ask for a confirmation. Before, the button opened the function's own page and sent nothing. A function that already reads `args.recordId` needs no change.
- **Functions without parameters** get their arguments unchecked, as before. Once a function declares a parameter, a record table or a query, the server refuses arguments it does not know.
- **Who may change them:** the parameters, record table and query of a function count as code. Changing more than labels and help texts needs a Master Admin.
- **Scripts:** one `ctx` serves a whole save or function call. Code that set a value on `ctx` in one handler and relied on another handler not seeing it needs a change. `update()` in a function writes only the fields it set.
- **Rollback to 1.9.1:** first take `parameters`, `recordTable` and `query` out of every function, in the Designer or with a package. 1.9.1 does not know them, and with one such function left **no application of the instance opens**. Your records stay as they are, and updating to 1.10.0 again opens the applications. Function tokens do not work in 1.9.1.
- **Packages:** 1.9.1 refuses a package with these settings. Update the receiving instance first.
- **More than 4 MiB of script code:** 1.9.1 cannot load it. Do not go back once an instance holds more.
- **Memory:** an instance with 1 MiB or more of scripts keeps two loaded script workers ready. See [How much code](scripts.md#how-much-code).

## Moving to 1.9.1

1.9.1 keeps schema 11 and adds no tables. Update from 1.9.0 in the browser or on the command line; records and settings stay.

- **Read-only fields:** scripts and functions can now set them with `insert()` and `update()`. If a function writes values it gets from its caller, check that it does not pass on a value for a read-only field that people must not choose. 1.9.0 refused such a write. See [Read-only fields](scripts.md#read-only-fields).
- **Rollback to 1.9.0:** 1.9.0 refuses these writes again, so a save or function that relies on them stops with an error. Records stay as they are.

## Moving to 1.9.0

1.9.0 keeps schema 11 and adds no tables. Update from 1.8.x in the browser or on the command line; records and settings stay.

- **Rollback to 1.8.x:** first take `URL` and `URLSearchParams` out of your scripts and functions, and the words listed under [Not available](scripts.md#not-available) where they name a property. 1.8.x does not load code with `URL` or such a name, and then no script of the instance runs. A function with only `URLSearchParams` loads, but stops with an error when it runs. An instance without such code rolls back as usual.
- **Packages:** 1.8.x refuses a package with code that it does not load, but accepts one that only uses `URLSearchParams`. Update the receiving instance first.
- **Import and change previews** now check scripts. A package that 1.8.x refused only after **Confirm** now shows the error in the preview.
- **View tokens:** an added Master Admin revokes their own tokens and those of people who are not Master Admins. The primary owner revokes any token.

## Moving to 1.8.0

1.8.0 keeps schema 11 and adds no tables. Update from 1.7.x in the browser or on the command line; records and settings stay.

- **Menu:** the app switcher is now the narrow bar at the left. An app with up to 12 pages starts with its menu groups open; larger menus start closed. Groups that people closed before the update stay closed.
- **Colours and fonts:** the screens use new colours and the fonts that come with the server. Printed reports keep their own colours and fonts.
- **View tokens:** tokens made through the API keep working and appear on the new **View Tokens** screen.

## Moving to 1.7.0

1.7.0 keeps schema 11 and adds no tables. Update from 1.6.x in the browser or on the command line; records and settings stay.

- **Printed reports:** text in the header, footer and detail bands now ends at the right page margin. Right-aligned, centred and long text there can move or wrap earlier. Text that starts close to the right margin, such as a page number, can wrap onto a second line, and a low header or footer cuts that line off. Print your important reports once after the update, and move such text to the left if needed. Text that starts at or past the right margin still prints whole from where it starts, so nothing is lost.
- **Saved filters:** filters saved before 1.7.0 hold only the search and the sort order. Save them again to include the field conditions.
- **Removing an application:** documents archived before 1.5.0 stay in the archive when their owner cannot be proved. They no longer stop the removal, unless they belong to another application's table and name a field the removed application added to it. See [Administration](administration.md).

## Moving to 1.6.0

1.6.0 keeps schema 11 and adds no tables. Update from 1.5.x in the browser or on the command line; records and settings stay.

- **Rollback to 1.5.x:** clear **Decimal places** on every field in the Designer first, and apply the change. 1.5.x does not know this setting and cannot load an app that uses it. An instance that never set it rolls back as usual.
- **Packages:** 1.5.x also refuses a package with a field that sets **Decimal places**. Update the receiving instance first.
- **Deleted attachments:** the server now frees the disk space of files that nothing has used for 30 days. The first run is about a minute after the start. See [Disk space of deleted files](administration.md#disk-space-of-deleted-files).
- **Numbers:** decimal numbers show at least two decimals and thousands separators. Stored values do not change.

## Moving to 1.5.0

1.5.0 adds four tables (`CREATE TABLE IF NOT EXISTS`) and keeps schema 11. Update from 1.4.x in the browser or on the command line; records and settings stay.

- **Rollback to 1.4.x:** live data stays. Master Admins other than the primary owner have only their ordinary roles while 1.4.x runs. They are Master Admins again after you return to 1.5.0.
- **Licensed applications:** if you removed a licensed application in 1.5.0 and import it again while 1.4.x runs, 1.4.x does not accept its earlier licence. Return to 1.5.0 or use a renewed licence.
- **Linking an SSO account:** a link that was started before the update has to be started again.

## Moving to 1.4.0

1.4.0 adds eleven AI tables (`CREATE TABLE IF NOT EXISTS`) and keeps schema 11. Update from 1.3.x in the browser or on the command line; records and settings stay.

- **Rollback to 1.3.x:** live data stays. Assistant conversations are stored in tables that 1.3.x does not read, so nobody sees them there, the Master Admin included. 1.3.x also does not apply their retention period; it applies again after you update. Deleting an account in 1.3.x still deletes that person's assistant conversations.
- **Returning to 1.4.0 after a metadata change in 1.3.x:** if anything in the metadata was changed while 1.3.x ran, AI data access is off for every app and pending proposals cannot be confirmed. Open **Settings → AI data access**, choose the tables and fields again for each app and save. Proposals from before the change stay cancelled.

## Moving to 1.3.0

1.3.0 keeps schema 11. Update from 1.2.x in the browser or on the command line; records and settings stay.

- **After a browser update alone:** **Settings → Backups** (create, verify, download and delete), the readable **Settings → Instance** page and the script worker fix work right away.
- **Requires the 1.3.0 Compose image or Home kit once:** restoring from the browser (needs the 1.3.0 runner) and the updated command-line `backup`, `verify-backup`, `recover`, `restore`, `key-export` and `key-import` commands.
- **After updating, make a new backup, and run the 1.3.0 `key-export` once the new image or kit is installed:** backups made by 1.2.1 and earlier (format 1) did not include archived documents or installed fonts, and `key-export` did not export the field encryption key. See [Backups and restore](backups.md).

## Moving to 1.0

1.0.0 is a fresh install. It does not read, convert or update data from 0.x, and the 0.32 updater cannot apply it. It refuses a 0.x data folder or volume and leaves it unchanged. Install 1.0.0 with a new folder, volume and address, and keep the 0.32 kit for as long as you need the old data.

From 1.0.0 on, updates between signed releases work from the browser and from the command line. The [Home](../deploy/home/README.md) and [Compose](../deploy/compose/README.md) guides show how to allow browser updates.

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

The browser can roll back only to a release that was itself installed as a signed update. If the older version came from the kit, use the command line.

Releases use Ed25519 signatures. The runner and kit fix the trusted public key; no environment variable or option adds a key. Its ID is `781da968342b1480`; its SHA-256 DER fingerprint is `781da968342b14803b90549c881e38b57b4570c65c771144a52e5b42c10943b8`. Downloads use HTTPS from GitHub Releases of `emu479p01/formalys`; images come from `ghcr.io`. A person who can write files as the service Unix user can tamper with the installation. Signatures protect downloads, not a compromised account.

Each release contains `formalys-web-X.Y.Z-linux-x86_64`, Home and Compose kits with `.sha256` files, `manifest.json`, `manifest.sig`, `SHA256SUMS`, and `formalys-update-X.Y.Z-linux-x86_64.tar.gz` for offline use. The ghcr image is pinned by digest. With the trusted public key and release files in the current directory, verify manually:

```bash
openssl pkeyutl -verify -pubin -inkey 781da968342b1480.pem -rawin -in manifest.json -sigfile manifest.sig
sha256sum -c SHA256SUMS
```

See [releasing](releasing.md) and the kit guides for details.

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

- **Trusted stopped backups only**: requires an already initialized, stopped instance (launcher lock held, no active server or listener on the configured address, by default `127.0.0.1:18443`). `NAME` must be the backup directory basename only (`formalys-YYYYMMDDTHHMMSSZ` with an optional `-<digits>` suffix). Symlinks, path traversal, non-regular files, unexpected files, SQLite sidecars (`-wal`, `-shm`, `-journal`), databases whose schema does not match the sibling `formalys-web` binary (10 for 0.28 through 0.30, 9 for 0.19 through 0.27, 8 for 0.18, 7 for 0.17, 6 for 0.13 through 0.16), corrupt databases, and form/history mismatches are rejected.
- **Current key and identity check**: `verify-backup` inspects a private scratch copy using embedded Python 3 stdlib (`PRAGMA integrity_check`, `PRAGMA foreign_key_check`, the schema version and tables of a reference database created by the sibling binary, including `saved_views` from schema 6, form history match, the stored origin identity, and the `alice` designer `inventory` key digest match against the current local key file). Neither the source backup nor the live database is modified, and no secrets or raw database details are logged.
- **No automatic activation**: `recover` runs the same checks and writes a new `0600` database only to `$FORMALYS_HOME/recovered/NAME/formalys.db` inside private `0700` directories (refusing to overwrite existing output). It clears `sessions`, `import_previews` and pending core change previews in the recovered copy only, while retaining `records`, `events`, grants/principals, forms, catalogs, `form_history` and `saved_views`. It never swaps the live database automatically. Activation is a manual offline step described in [deploy/home/README.md](../deploy/home/README.md#back-up-and-restore) and [deploy/compose/README.md](../deploy/compose/README.md).
- **Restored roles and grants risk**: activating a recovered copy restores principals, key digests and viewer editor/app-admin grants from the backup point in time. Any keys, app-admin privileges or viewer editor grants revoked or downgraded after that backup will work again once activated (sessions are cleared, so users must sign in again). Review and revoke or reissue affected keys immediately after manual activation. TLS certificates and key files are not recovered from database backups.

## Upgrade to schema 7 (0.17)

Stop every older server and keep a private offline backup first. A 0.17 server then upgrades a schema 6 database in place, in one transaction, to bind field identities and record values to durable field IDs. No record, form revision, catalog setting, key or grant changes. Keep the backup as the rollback point. Never run 0.16 on the upgraded file.

Use the 0.16 kit to verify or recover a pre-upgrade schema 6 backup. To recover one with 0.17, first recover it with the 0.16 kit, activate the recovered copy, and then start 0.17 so that it upgrades.

## Upgrade to schema 6 (0.13 and 0.14)

Stop every older server and make an offline private backup first. Then start the 0.13 or 0.14 server against the existing database (0.14 stays on schema 6 with no migration from 0.13). A schema 5 database upgrades transactionally to schema 6, which adds an empty `saved_views` table. Schema 0, 3 or 4 databases pass through schema 5 to schema 6 in the same way. Records, catalog settings, form history, keys and fields are unchanged.

Never run 0.12 or an older version on a file that 0.13 or a later release has opened. To go back, stop the server, restore the backup and start the older binary, as described in the [native guide](../deploy/home/README.md). The simulated CLI database stays separate and is not upgraded by the web binary.

A schema 5 backup, such as one taken with the 0.12 kit, is not accepted by the 0.13 or 0.14 `verify-backup` or `recover`. They fail with `database is not schema version 6`, and nothing is written. Either recover it with the 0.12 kit first and then activate the recovered copy, or start 0.13 or 0.14 directly on the stopped database after a backup of it.

## Upgrade to schema 5 (0.5)

Before opening an existing web database of schema 0, 3 or 4 with the 0.5 server, stop all older servers and make an offline backup. Back up the database file and its SQLite journal, WAL or shared-memory sidecars, if present.

After verifying the origin, instance and `ENV`, opening the database upgrades it transactionally to schema 5. Schema 5 adds form history: it seeds one snapshot of each existing app's current form, with no earlier history invented and no actor recorded, and changes no records, catalog settings, keys or fields. To go back, restore the backup with the older binary. The simulated CLI database stays separate and is not upgraded by the web binary.

A schema 5 backup taken with the 0.12 kit is verified and recovered with the 0.12 kit. Starting 0.13 or later on it then upgrades it to schema 6; the [native guide](../deploy/home/README.md) describes both routes.
