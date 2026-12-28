# Backups and restore

[Documentation index](README.md)

Back up, verify, download, delete and restore an instance from **Settings → Backups** (Master Admins; only the primary owner restores), or from the command line with the [Home](../deploy/home/README.md#back-up-and-restore) or [Compose](../deploy/compose/README.md#back-up-and-recover) kit.

## Contents

- [What a backup holds](#what-a-backup-holds)
- [Create, verify, download and delete](#create-verify-download-and-delete)
- [Restore this instance in the browser](#restore-this-instance-in-the-browser)
- [What happens to accounts, sessions, SSO and the password](#what-happens-to-accounts-sessions-sso-and-the-password)
- [How a failed restore goes back](#how-a-failed-restore-goes-back)
- [Move to another machine](#move-to-another-machine)

## What a backup holds

From 1.3.0, every new backup uses format 2 and is stored in `backups/formalys-YYYYMMDDTHHMMSSZ/` with private permissions (`0700` folders and `0600` files).

A format 2 backup holds:

- `web.db`: the SQLite database (accounts, roles, apps, records, audit log)
- `config` and `instance.json`: instance configuration and identity
- `files/`: attachments and uploaded files
- `archive/`: archived documents
- `fonts/`: installed custom fonts
- `manifest.json`: format version (`2`), schema version (`11`), instance identity, the SHA-256 hash of every file, and the IDs of the encryption keys the set needs (`key_id` and `field_key_id`, or `null` when no field key is recorded)

A backup never holds:

- Encryption keys (`encryption.key` and `field-encryption.key`). Export them separately with `key-export`.
- Provider client secrets (`oidc-secret`, `google-fonts.key` and secret files under `files/`). Re-enter them after moving to a new machine.
- TLS certificates and keys, logs, or in-progress upload and scratch files.

Backups made by 1.2.1 and earlier are format 1. They do not include `archive/` or `fonts/`. Format 1 sets can still be verified and restored, and Formalys warns when archived documents or installed fonts are missing.

## Create, verify, download and delete

Open **Settings → Backups** as the Master Admin. The page shows free disk space, the estimated size of a new backup, and the list of sets (newest first).

- **Create backup:** runs online without stopping the service. Formalys checks that free space covers the estimated size plus 256 MiB, copies the database with the SQLite backup API, copies every attachment, archived document and installed font referenced by that snapshot, checks all hashes and integrity, and makes the set visible only after it passes. One backup or verification job runs at a time.
- **Verify:** checks every filename, permission, SHA-256 hash, SQLite database integrity, instance identity and encryption key IDs. The last check time and result are shown in the list.
- **Download:** asks for a fresh password sign-in, then starts a single-use download link (valid for 60 seconds, bound to your account and session) that streams `NAME.tar` with private permissions kept. Keep the file private.
- **Delete:** asks for confirmation and a fresh password sign-in. Deletion is refused while a backup job or restore is running.

## Restore this instance in the browser

Only the [primary owner](administration.md#primary-owner-and-master-admins) can restore. Browser restore replaces the live data of this same instance with a verified backup set. It requires the 1.3.0 update runner and the same host grant as browser updates (`update-operator grant`). When the runner is missing, older than 1.3.0, or not granted, the page shows the exact command to run on the server while **Create backup**, **Verify** and **Download** stay available.

1. Select **Restore** on a backup in **Settings → Backups**.
2. Review the preview: it compares the backup and current counts of accounts, applications, records, attachments and archived documents, and lists every warning.
3. If the field encryption key does not match (`field_key_mismatch`), **Restore backup** is blocked because encrypted fields cannot be read without the original field key. A backup taken before the owner setup was finished (`owner_setup_pending`) is also blocked: nobody could sign in afterwards, so restore it on the server instead.
4. Type the instance name to enable **Restore backup**, then confirm with a fresh password sign-in.
5. The page follows the restore across the server restart and then offers **Go to sign in**.

When the session ends or the connection is lost before the trial start, the page cannot know the result. Sign in and open **Settings → Backups**, which shows the result of the last restore. Try your current password first; if it does not work, use the password from the time of the backup.

**Attachments added after the backup:** the restored database does not know them. The server deletes them from its storage once they are more than 30 days old. The safety backup made before the restore still has them.

## What happens to accounts, sessions, SSO and the password

- Everything saved after the backup (accounts, roles, apps, records and settings) is replaced by the backup contents.
- All active sessions end immediately, and pending sign-ins and link intents are cleared.
- Single sign-on (SSO) is switched off. Turn it back on after signing in if needed.
- Sign in afterwards with the primary owner's password from the time of the backup. If the primary owner in the backup differs from the current one, the one in the backup takes effect. The list of Master Admins also comes from the backup, so check it afterwards.
- The installed Formalys version does not change, and rolling back to the previous version still works afterwards.

## How a failed restore goes back

1. While the service is still running, the runner verifies the backup and prepares a sanitized copy. If verification fails or an existing archive file conflicts with the backup, the restore stops with no downtime.
2. The runner stops the service, creates a full safety backup of the current state (kept in the backups list), and takes a database snapshot.
3. Attachments, archived documents and installed fonts from the backup are added without deleting live files.
4. The runner swaps `web.db` and starts a trial run of the server.

Because files are added before the database is swapped, a restore that went back can leave files behind that were repaired from the backup.

If the trial fails to pass its health check, or if the process is interrupted at any point before commit, the runner restores the database snapshot and restarts the previous state cleanly. Either the old database or the restored one runs, never a mix.

While a restore takes its safety backup, `update-operator grant` and `revoke` wait until it has finished.

## Move to another machine

Moving an instance to another machine is done on the command line so the encryption keys stay separate from the backup archive:

1. Create and verify a backup in the browser (or on the command line) and download `NAME.tar` (or pack the backup folder with `tar -cpf`).
2. On the source server, run `key-export --file PATH`. This writes the instance encryption key to `PATH` and, when the instance has a field encryption key, writes it to `PATH.fields`.
3. Transfer the backup archive and both key files separately, keeping all of them private.
4. On the new machine, unpack the archive with `tar -xpf`, import the keys with `key-import`, and run `restore`.

For the exact commands, see the [Home kit guide](../deploy/home/README.md#back-up-and-restore) or the [Compose kit guide](../deploy/compose/README.md#back-up-and-recover).

`key-import` and `restore` leave an empty lock file whose name ends in `.restore-lock` beside the new state directory. It holds no data.
