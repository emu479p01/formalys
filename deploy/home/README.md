# Formalys Home launcher

> For 0.31 signed updates, offline bundles and rollback, follow the [upgrade guide](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#signed-updates-031-and-later). Installing a newer kit or image does not switch the selected version. For 0.32 browser updates, grant a designer locally with `update-operator grant` as described in [browser updates](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#browser-updates-032).

This directory contains a portable Linux x86-64 Bash launcher for one fixed
synthetic **DEV** Formalys instance:

- origin: `https://formalys.test:18443`
- bind: IPv4 `127.0.0.1` only
- instance: `home` by default (set `FORMALYS_INSTANCE` for another name, 0.30)
- environment: `DEV` by default (set `FORMALYS_ENV`, 0.30)
- initial user: `alice`, designer, app `inventory`

The launcher uses a sibling `formalys-web` binary and the host tools
`python3`, OpenSSL, `curl` and `flock`. It works with Formalys **0.3**, **0.4**,
**0.5**, **0.6**, **0.7**, **0.8**, **0.9**, **0.10**, **0.11**, **0.12**, **0.13**, **0.14**, **0.15**, **0.16**, **0.29** and **0.30** `formalys-web` binaries that keep the `init` /
`issue` / `serve` CLI and public `GET /api/context`. The 0.8.0 change (printable
record reports) and the 0.9.0 change (CSV export of record reports) and the 0.10.0 change (record summary charts) and the 0.11.0 change (record sorting) and the 0.12.0 change (value filter from the report summary) are in the web studio only; those launcher commands are unchanged. The 0.13.0 change (saved views) and the 0.14.0 change (CSV record import, which stays on web schema 6 and reuses `import_previews` without a database migration) are in the web studio; the 0.15.0 change (DEV app-admin viewer create, rotate key and remove via `POST /api/members/manage`, still on web schema 6 with no migration) is also web-studio-only. The 0.16.0 change (compatible Designer field changes while records exist, still on web schema 6 with no migration) is also web-studio-only. The same launcher works without changes through 0.16.0, and `start`, `stop` and `backup` keep the same names and arguments. The 0.7.0 `verify-backup`
and `recover` commands run inside the launcher via embedded Python 3 stdlib and
accept clean offline backups whose schema matches the sibling `formalys-web`
binary: **schema 9** for 0.19, **schema 8** for 0.18, **schema 7** for 0.17, **schema 6** for 0.13 through 0.16, and **schema 5** for 0.12. The launcher does not use
Docker, does not talk to EMU, and does not require `sudo` or any system file
edits.

This is a local synthetic sandbox. It is not production hosting, not a public
listener by default, and not an EMU migration. Version 0.29.0 adds a
configurable origin, a proxy mode and an offline origin move, so the same kit can
sit behind a public name. Read [public access](../../docs/public-access.md)
before you expose it; the sandbox limits still apply.

Version 0.30.0 lets one machine run several instances, for example DEV, UAT and
PROD, each with its own origin, listen port, state directory and tunnel. It adds
`FORMALYS_INSTANCE` and `FORMALYS_ENV`. See
[several instances on one server](../../docs/public-access.md#several-instances-on-one-server-0300).

Proxy mode (`serve-proxy`) and `move-origin` (`origin-move`) need the 0.29
`formalys-web` binary. Version 0.30.0 changes no web code; its instance and
environment settings are handled by the launcher.

## Kit layout

Keep the kit's files together in one private directory on the server:

```text
formalys-home
formalys-web
formalys-runner.py
build-info.json
release-keys/
```

`formalys-web` is the release binary. Do not commit that binary to git.
`formalys-home` looks for the other files beside itself. Without
`formalys-runner.py`, `build-info.json` and `release-keys/`, the kit starts
the 0.30 way and signed updates are not available.

Optional: keep this `README.md` with the kit.

## Origin, mode and listen address (0.29.0)

`init` reads three settings from the environment and stores them in
`$FORMALYS_HOME/config` (mode `0600`). Later commands use the stored values.

| Variable | Default | Meaning |
|---|---|---|
| `FORMALYS_ORIGIN` | `https://formalys.test:18443` | `https://HOST` or `https://HOST:PORT`. HOST is a lowercase DNS name with at least two labels, of any TLD. IP literals, port `443`, uppercase letters, paths and an all-numeric last label are refused. |
| `FORMALYS_MODE` | `tls` | `tls` serves HTTPS with the state's certificate through `serve`. `proxy` serves plain HTTP through `serve-proxy` for a proxy on the same host. |
| `FORMALYS_LISTEN` | `127.0.0.1:<origin port>`, or `127.0.0.1:18443` without a port | `ADDR:PORT` with an IP literal and a port of 1024 or more. Required when the origin has no port or its port is below 1024. Proxy mode accepts loopback only. |

Rules:

- If `FORMALYS_ORIGIN`, `FORMALYS_MODE` or `FORMALYS_LISTEN` is set and differs
  from the stored value, the launcher stops with an error. For an origin
  change, use `move-origin NEW`, and only while the server is stopped.
- State created before 0.29 has no config file. The launcher then uses the
  default origin, `tls` and `127.0.0.1:18443`.
- Mode and listen address are fixed at `init`. This release has no command to
  change them. Use a new state directory and restore the data with the offline
  backup and recovery commands.
- In `proxy` mode, `start` runs `serve-proxy --listen ADDR:PORT`. `status` and
  the health check use plain HTTP to the listen address with the origin
  authority in `Host`. In `tls` mode they use verified HTTPS with `tls/ca.crt`.
- X-Forwarded headers are never trusted. Host and Origin must match the stored
  origin exactly.

Example: a public name behind a proxy on the same host.

```bash
FORMALYS_ORIGIN=https://forms.example.com \
FORMALYS_MODE=proxy \
FORMALYS_LISTEN=127.0.0.1:18080 \
./formalys-home init
./formalys-home start
```

## Instance and environment (0.30.0)

`init` reads two more settings from the environment and stores them in
`$FORMALYS_HOME/config` with the origin, mode and listen address.

| Variable | Default | Meaning |
|---|---|---|
| `FORMALYS_INSTANCE` | `home` | Instance name: 1 to 48 characters, first `a` to `z`, then `a` to `z`, `0` to `9`, `_` or `-`. It is stored as `instance=`. |
| `FORMALYS_ENV` | `DEV` | `DEV`, `UAT` or `PROD`. It is stored as `env=`. |

Rules:

- Both are read at `init` and cannot be changed afterwards. There is no move
  command for them.
- If `FORMALYS_INSTANCE` or `FORMALYS_ENV` is set after init and differs from
  the stored value, the launcher stops with an error.
- Re-running `init` without `FORMALYS_INSTANCE` keeps the stored instance.
- Set `FORMALYS_INSTANCE` on every command for an instance other than `home`
  (or set `FORMALYS_HOME`). Without it, the launcher reads the `home` state
  directory.
- A config without `instance=` and `env=` lines, which is what 0.29 wrote, means
  `home` and `DEV`. A missing config file keeps the 0.28 and 0.29 defaults.
- Environment rules are the ones described in the
  [web guide roles and permissions](../../docs/web.md#roles-and-permissions):
  `UAT` and `PROD` are read-only for designers and record writes.

## State directory

By default, private state lives in:

```text
$HOME/.local/share/formalys-home
```

For an instance other than `home`, without `FORMALYS_HOME`, the default is
`$HOME/.local/share/formalys-<instance>`. For example, `FORMALYS_INSTANCE=uat`
uses `$HOME/.local/share/formalys-uat`.

Override it with an absolute `FORMALYS_HOME` path for isolated tests.

Two instances must never share a state directory or a listen port. `init`
refuses a state directory that belongs to another instance when
`FORMALYS_INSTANCE` names a different one. A busy listen port stops `start`
with a message that another instance may use it. The
launcher creates the directory with mode `0700` and files with a restrictive
umask.

State includes the SQLite database, the server certificate and key, the public
CA certificate `tls/ca.crt`, the local designer key file, runtime PID identity,
stopped backups (`backups/`), and staged recovered copies (`recovered/`). The
launcher stores **only the public CA certificate**. It generates a local CA,
signs a SAN certificate for `formalys.test`, then discards the CA private key.

Re-running `init` does not overwrite the database, certificates or designer
key, and does not rotate the key.

## Commands

Run these on the server from the kit directory:

```bash
./formalys-home init
./formalys-home start
./formalys-home status
./formalys-home key
./formalys-home backup
./formalys-home verify-backup formalys-20261219T060000Z
./formalys-home recover formalys-20261219T060000Z
./formalys-home stop
```

| Command | Behaviour |
|---|---|
| `init` | Create the database, local TLS material and the initial `alice` designer key for `inventory`. Safe to re-run: existing state is left unchanged. |
| `start` | Start the update supervisor detached. The supervisor owns `formalys-web serve` (TLS mode) or `serve-proxy` (proxy mode) on the stored listen address, by default `127.0.0.1:18443`. After a reboot, run `start` again. |
| `status` | If the owned supervisor is running, fetch `GET /api/context`: with verified HTTPS in `tls` mode, or over plain HTTP to the listen address in `proxy` mode. |
| `stop` | Signal the supervisor only after verifying the owned PID, `/proc` start time, kit and instance identity. The supervisor then stops the web child. |
| `update-operator grant USER APP` | Grant browser update access to an existing designer principal in that app. The grant is bound to the principal's current key digest. |
| `update-operator revoke USER APP` | Remove a browser update grant. Queued browser jobs for that grant are refused. |
| `update-operator list` | List current update grants. |
| `backup` | Copy the stopped database, and any SQLite sidecar files, into a new `backups/formalys-<UTC time>` directory under the state directory. Refuses while the server or its port is live. Unchanged in 0.7.0. |
| `verify-backup NAME` | Verify a trusted stopped backup whose schema matches the sibling binary at `$FORMALYS_HOME/backups/NAME/formalys.db` using a private scratch copy without modifying the backup or live database. Refuses while the server or port `18443` is live. |
| `recover NAME` | Run all `verify-backup` checks and publish a cleaned `0600` database only to `$FORMALYS_HOME/recovered/NAME/formalys.db` (no overwrite, no automatic activation). Clears sessions, import previews and pending core change previews in the copy only. |
| `move-origin NEW` | Stopped instance only. Store a new origin in `config`, rebind the database, revoke every session and keep all access keys valid. Mode and listen address are unchanged. In `tls` mode a host change regenerates the local CA and certificate, so reinstall `tls/ca.crt`. A backup taken before the move keeps the old origin; `verify-backup` and `recover` still accept it with a note. `FORMALYS_ORIGIN` may hold the old or the new origin during the move. |
| `health` | Exit 0 when the live `/api/context` matches this instance (TLS or proxy mode). No lock and no pid checks; the Compose healthcheck uses it. |
| `key` | Print the local designer key. This is the only command that prints the key. |

`status` uses this curl call for the default origin:

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert "$FORMALYS_HOME/tls/ca.crt" \
  https://formalys.test:18443/api/context
```

Replace `$FORMALYS_HOME` with the actual state directory. Certificate
verification stays on.

The designer key is written to a `0600` file during `init` and is never
logged. Do not paste it into chat, tickets or shell history files you share.

## Verify and recover a stopped backup (0.7.0)

Use `verify-backup` and `recover` on **trusted stopped backups** inside an
already initialized, stopped Home state directory containing synthetic private
data only. `backup` itself is unchanged.

```bash
./formalys-home stop
./formalys-home verify-backup formalys-20261219T060000Z
./formalys-home recover formalys-20261219T060000Z
```

### Prerequisites and accepted backup names

- The Home state directory must already be initialized and **stopped**. Both
  commands hold the launcher lock (`$FORMALYS_HOME/lock`) and refuse if the
  owned server is running, a PID record points to a live process, or the
  configured listen address (by default `127.0.0.1:18443`) has an active listener.
- `NAME` must be the **basename only** of a directory under
  `$FORMALYS_HOME/backups/`, matching `formalys-YYYYMMDDTHHMMSSZ` with an
  optional `-<digits>` suffix (for example `formalys-20261219T060000Z` or
  `formalys-20261219T060000Z-12345`). Path separators, `..`, and symlinks are
  rejected.

### What `verify-backup NAME` checks

`verify-backup` reads `$FORMALYS_HOME/backups/NAME/formalys.db` via a private
scratch copy (using embedded Python 3 stdlib `sqlite3`) and rejects the backup
if any of the following fail:

- **Clean single-file backup layout**: the backup directory and `formalys.db`
  must be non-symlink regular entries, with **no unexpected files and no SQLite
  sidecar files** (`-wal`, `-shm`, `-journal`, etc.).
- **SQLite integrity and schema**: `PRAGMA integrity_check` and
  `PRAGMA foreign_key_check` must pass; the database must have the schema
  version of a reference database created by the sibling `formalys-web` (6 for
  0.13 and 0.14, 5 for 0.12) and the same tables (`web_identity`, `forms`, `principals`,
  `sessions`, `events`, `records`, `catalogs`, `import_previews`,
  `form_history`, and `saved_views` from schema 6), with matching current
  `forms` / `form_history` state. A mismatch is reported as
  `database is not schema version N`, or `database tables do not match schema version N`,
  where N is the reference version.
- **Home identity**: `web_identity` must match `home`, `DEV`, and
  `https://formalys.test:18443`.
- **Current key match**: the backup's `alice` designer (`inventory`) key digest
  must match the **current** local key file (`$FORMALYS_HOME/alice-designer.key`).

`verify-backup` never modifies the source backup or the live
`$FORMALYS_HOME/formalys.db`, and never logs secrets or raw database details.

### What `recover NAME` publishes

`recover` runs all `verify-backup` checks, then prepares a cleaned copy:

- Publishes **only** a new `$FORMALYS_HOME/recovered/NAME/formalys.db` with
  mode `0600` inside `0700` private directories.
- **No overwrite**: refuses if `$FORMALYS_HOME/recovered/NAME` already exists.
- **Cleaned transient state**: clears sessions, import previews and pending core change previews in the
  recovered copy only so old sessions and pending import previews cannot be
  replayed.
- **Retained application data**: preserves `records`, `events`, `principals`
  (roles and grants), `forms`, `catalogs`, `form_history` and `saved_views` from
  the backup.
- Never modifies the source backup or the live `$FORMALYS_HOME/formalys.db`,
  and never logs secrets or raw database details.
- **No automatic activation**: `recover` does **not** swap the live database or
  start the server.

### Manual activation

If you decide to activate a recovered copy:

1. Confirm the server is stopped (`./formalys-home stop`, then
   `./formalys-home status`).
2. Move the current `$FORMALYS_HOME/formalys.db` and any SQLite sidecar files
   (`-wal`, `-shm`, `-journal`) into a separate private backup directory outside
   git. Never mix sidecars from the previous live database with the recovered
   file.
3. Copy `$FORMALYS_HOME/recovered/NAME/formalys.db` to
   `$FORMALYS_HOME/formalys.db` with mode `0600`.
4. Start the server with `./formalys-home start` and verify with
   `./formalys-home status`.
5. Immediately review restored users, roles and grants (see below). Any data
   written after the backup timestamp is discarded once activated.

### Restored roles, current key and recovery limitations

- **Restored roles and grants risk**: because `recover` keeps `principals`
  (roles, `app_admin`, `editor` grants and principal key digests) from backup
  time, activating a recovered database **reinstates any user keys, app-admin
  privileges or viewer editor grants that were revoked, downgraded or rotated
  after the backup was taken**. Clearing `sessions` and `import_previews`
  forces fresh login and fresh import previews, but previously valid keys still
  present in the backup can sign in again after activation. Audit principals
  and revoke or reissue affected keys immediately after activating a recovered
  database.
- **Current key requirement**: verification checks the backup against the
  current `$FORMALYS_HOME/alice-designer.key`. Backups from another Home
  directory, from before re-initialization, or from before rotating `alice`'s
  key are rejected.
- **Trusted stopped backups only**: intended only for trusted private offline
  backups of synthetic data. Do not pass untrusted SQLite files. Hot/online
  backups, backups whose schema does not match the sibling binary (see
  [Schema 5 backups and the 0.13 kit](#schema-5-backups-and-the-013-or-014-kit)), and
  backups containing SQLite sidecars (`-wal`, `-shm`, `-journal`) are rejected.
- **Database only**: `verify-backup` and `recover` do not check or recover TLS
  certificates, `server.key` or `alice-designer.key`.

## Manual upgrade from 0.29 to 0.30 with the same state

Formalys 0.30.0 stays on **web schema 10**, so there is no database migration.
The 0.29 config has no `instance=` and `env=` lines. The 0.30 launcher reads it
as `home` and `DEV`, and does not rewrite it on `start`, `status` or `stop`.

1. Run `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Run `./formalys-home backup` and keep the backup, the 0.29 kit and the 0.29 binary.
3. Copy the 0.30 `formalys-home` and `formalys-web` into the kit directory and
   make them executable. Do not edit the state directory.
4. Run `./formalys-home start`, then `./formalys-home status`. For the default
   state it must return `{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}`
   or the origin you set before.

Do not set `FORMALYS_INSTANCE` or `FORMALYS_ENV` on an existing 0.29 state
unless they are `home` and `DEV`. To run another instance, use the 0.30
instructions in [public access](../../docs/public-access.md#several-instances-on-one-server-0300)
with a new state directory.

## Manual upgrade from 0.28 to 0.29 with the same state

Formalys 0.29.0 stays on **web schema 10**, so there is no database migration.
Existing state has no `config` file. The launcher then keeps the default origin,
`tls` mode and `127.0.0.1:18443`, so an unchanged default installation needs no
changes to its state.

1. Run `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Run `./formalys-home backup` and keep the backup, the 0.28 kit and the 0.28 binary.
3. Copy the 0.29 `formalys-home` and `formalys-web` into the kit directory and
   make them executable. Do not edit the state directory.
4. Run `./formalys-home start`, then `./formalys-home status`. For the default
   origin it must return `{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}`.

To use a new origin, run `move-origin` while stopped (see the commands table).
Rolling back after `move-origin` means restoring the backup taken before the
move with the 0.28 kit, because the 0.28 launcher only knows the default origin.

## Manual upgrade from 0.18 to 0.19 with the same state

The first open with the 0.19 binary upgrades schema 8 to schema 9, including
when an operator command opens the database before the server starts. Existing
core bindings and app state stay in place. The launcher commands are unchanged.

1. Stop the service and create a backup with `./formalys-home backup`. Keep
   the backup, the 0.18 kit and the existing Home keys and certificates.
2. Start the 0.19 kit with the same state directory. Check `./formalys-home status`
   and inspect a bound app in Designer.
3. Create and verify a new stopped backup with the 0.19 kit before transferring
   packages or changing core versions.

Use the 0.18 kit to verify and recover a schema 8 backup. If you need to return
to 0.18, save a separate copy of the current stopped state, recover the schema 8
backup with the 0.18 kit, then activate that recovered copy. The restored copy
contains changes through the backup time. To return one app to an earlier core
version while keeping the installation at 0.19, use the operator's core change
preview and apply commands.

## Manual upgrade from 0.17 to 0.18 with the same state

Formalys 0.18.0 adds shared form cores and app layers in **web schema 8**.
The first open upgrades schema 7 in one transaction. Existing forms retain
their field IDs and remain independent until an operator binds them to a
core. Existing records, form history, saved views and roles are retained.

1. Run `./formalys-home stop` and confirm with `./formalys-home status`.
2. Run `./formalys-home backup` while stopped and keep the backup and the 0.17 kit.
3. Install the 0.18 kit and start it against the same state directory. Confirm
   status and check an existing form, record and saved view before binding apps.
4. Make a new stopped backup for the 0.18 kit.

Use the matching 0.17 kit for verification or recovery of a pre-upgrade
schema 7 backup. To roll back, stop 0.18, restore the pre-upgrade backup
and start with the 0.17 kit. Keep a separate copy of the current state
before restoring, since changes after the backup will be absent.

## Manual upgrade from 0.16 to 0.17 with the same state

Formalys 0.17.0 moves the instance to **web schema 7** (stable field IDs). The upgrade happens on first open with the 0.17 binary, in place, and no automatic deploy is involved. Run these from the kit directory:

1. Stop the server with `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Back up while stopped with `./formalys-home backup`. Note the `backup: <dir>` path it prints. This backup is the rollback point; keep it until the upgraded instance has been checked.
3. Move the 0.16 `formalys-web` binary to a private backup location outside git, copy the 0.17 `formalys-web` binary into the kit directory and make it executable. Leave `formalys-home` and the state directory untouched.
4. Start with `./formalys-home start`. The 0.17 binary upgrades schema 6 to schema 7 in one transaction. Records, catalog, keys and the certificate are unchanged. Then verify with `./formalys-home status`.

**Rollback.** If step 4 or the check fails, run `./formalys-home stop`, copy the backed-up `formalys.db` (and any sidecar files in the backup) back into `$FORMALYS_HOME` with mode `0600`, put the 0.16 binary back in the kit and run `./formalys-home start`. Never start 0.16 on a schema 7 database. Rolling back discards anything saved after the backup.

Use the 0.16 kit to verify or recover a pre-upgrade schema 6 backup. To recover one with 0.17, first recover it with the 0.16 kit, activate the recovered copy, and then start 0.17 so that it upgrades.

## Manual upgrade from 0.15 to 0.16 with the same state

Formalys 0.16.0 stays on **web schema 6** (compatible Designer form changes while records exist, with no database migration) and uses the same `formalys-home` launcher without changes:

1. Stop the server with `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Back up while stopped with `./formalys-home backup`.
3. Move the 0.15 `formalys-web` binary to a private backup location outside git, copy the 0.16 `formalys-web` binary into the kit directory and make it executable. Leave `formalys-home` and the state directory untouched.
4. Start with `./formalys-home start` and verify with `./formalys-home status`.

## Manual upgrade from 0.14 to 0.15 with the same state

Formalys 0.15.0 stays on **web schema 6** (DEV app-admin viewer create, rotate key and remove via `POST /api/members/manage`, with no database migration) and uses the same `formalys-home` launcher without changes:

1. Stop the server with `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Back up while stopped with `./formalys-home backup`.
3. Move the 0.14 `formalys-web` binary to a private backup location outside git, copy the 0.15 `formalys-web` binary into the kit directory and make it executable. Leave `formalys-home` and the state directory untouched.
4. Start with `./formalys-home start` and verify with `./formalys-home status`.

## Manual upgrade from 0.13 to 0.14 with the same state

Formalys 0.14.0 stays on **web schema 6** (reusing `import_previews` for CSV record import with no database migration) and uses the same `formalys-home` launcher without changes:

1. Stop the server with `./formalys-home stop`, then confirm with `./formalys-home status`.
2. Back up while stopped with `./formalys-home backup`.
3. Move the 0.13 `formalys-web` binary to a private backup location outside git, copy the 0.14 `formalys-web` binary into the kit directory and make it executable. Leave `formalys-home` and the state directory untouched.
4. Start with `./formalys-home start` and verify with `./formalys-home status`.

## Manual upgrade from 0.12 to 0.13 or 0.14 with the same state

Use this to move the Home kit from a 0.12 `formalys-web` to a 0.13 or 0.14 binary on the same database, keys and certificates. Nothing is re-initialised, and the designer key does not change. Run these from the kit directory:

1. Stop the server with `./formalys-home stop`, then run `./formalys-home status` and confirm it reports no running server.
2. Back up while stopped with `./formalys-home backup`. Note the `backup: <dir>` path it prints, under `$FORMALYS_HOME/backups/`.
3. Keep the 0.12 binary: move the current `formalys-web` out of the kit into a private location outside git. Copy the 0.13 or 0.14 `formalys-web` (and updated `formalys-home`) into the same kit directory and make them executable. Do not copy, edit or delete anything in the state directory.
4. Start with `./formalys-home start`. On first open, the 0.13 or 0.14 binary upgrades schema 5 to schema 6 in one transaction and adds an empty `saved_views` table. Records, catalog, keys and the certificate are unchanged.
5. Check with `./formalys-home status`, which must return `{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}` over verified HTTPS. Then sign in with `./formalys-home key` in the separate test profile, open **Records** for `inventory` and confirm the **Views** select lists **All records**.
6. Keep the backup until the Home instance has been checked.

**Rollback.** If step 4 or 5 fails, run `./formalys-home stop`. Copy the backed-up `formalys.db` (and any sidecar files that were in the backup) back into `$FORMALYS_HOME` with mode `0600`, put the 0.12 binary back in the kit, then run `./formalys-home start`. Never start the 0.12 binary on a database that 0.13 or 0.14 has opened unless the backup has been restored first. Rolling back discards anything saved after the backup.

### Schema 5 backups and the 0.13 or 0.14 kit

A schema 5 backup, such as one taken with the 0.12 kit, is not accepted by the 0.13 or 0.14 `verify-backup` or `recover`. They fail with `database is not schema version 6`, and nothing is written. Choose one of these ways to bring it forward:

- **Recover with the 0.12 kit, then start 0.13 or 0.14.** Run `verify-backup` and `recover` with the 0.12 kit and its binary on the stopped state. Review the restored roles and keys as described above, then activate the recovered copy manually. Start 0.13 or 0.14 with `./formalys-home start`, which upgrades it to schema 6.
- **Start 0.13 or 0.14 directly on the stopped database after a backup.** Stop the server, run `./formalys-home backup` to keep a copy of the current `formalys.db`, put the 0.13 or 0.14 binary in the kit and run `./formalys-home start`. The live database upgrades to schema 6 on first open. The rollback steps above apply if this fails.

## Manual upgrade from 0.4 to 0.5–0.7 with the same state

Use this to move the Home kit from a 0.4 `formalys-web` to a 0.5, 0.6 or 0.7 binary on the same database, keys and certificates (0.5, 0.6 and 0.7 all use schema 5, so moving between 0.5/0.6 and 0.7 needs no schema migration). Nothing is re-initialised, and the designer key does not change. Run these from the kit directory:

1. Stop the server with `./formalys-home stop`, then run `./formalys-home status` and confirm it reports no running server.
2. Back up while stopped with `./formalys-home backup`. Note the `backup: <dir>` path it prints, under `$FORMALYS_HOME/backups/`.
3. Keep the 0.4 binary: move the current `formalys-web` out of the kit into a private location outside git. Copy the 0.12.0 (or 0.5+) release `formalys-web` (and updated `formalys-home`) into the same kit directory and make them executable. Do not copy, edit or delete anything in the state directory.
4. Start with `./formalys-home start`. On first open, the 0.5+ binary upgrades schema 4 to schema 5 in one transaction and seeds form history. Records, catalog, keys and the certificate are unchanged.
5. Check with `./formalys-home status`, which must return `{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}` over verified HTTPS. Then sign in with `./formalys-home key` in the separate test profile, open **Designer** for `inventory`, and confirm **Form history** lists the current revision once, with no user.
6. Keep the backup until the Home instance has been checked.

**Rollback.** If step 4 or 5 fails, run `./formalys-home stop`. Copy the backed-up `formalys.db` (and any sidecar files that were in the backup) back into `$FORMALYS_HOME` with mode `0600`, put the 0.4 binary back in the kit, then run `./formalys-home start`. Never start the 0.4 binary on a database that 0.5+ has opened unless the backup has been restored first. Rolling back discards anything saved after the backup.

## Open the studio on the host

By default the server listens only on IPv4 loopback. On that machine itself,
`formalys.test` must resolve to `127.0.0.1` for a browser. The launcher does
not edit `/etc/hosts` or any trust store.

Use a **separate test browser profile**. Trust **only** the public CA file
`tls/ca.crt` from the state directory. Do not import `server.key`, the
designer key, or any CA private key. Do not disable certificate checks, and
do not use `curl -k`, `--insecure`, or browser ignore-certificate switches.

After the name resolves and the test profile trusts `ca.crt`, open:

```text
https://formalys.test:18443
```

Sign in with the value printed by `./formalys-home key`.

## Open the studio from another machine over SSH

Keep the Formalys listener on the server's loopback. Forward that loopback
port to the client loopback with this exact SSH forwarding:

```bash
ssh -L 127.0.0.1:18443:127.0.0.1:18443 USER@SERVER
```

On the **client**:

1. Add a hosts entry so `formalys.test` resolves to the client loopback:

   ```text
   127.0.0.1 formalys.test
   ```

2. Copy **only** the public CA certificate from the state directory on
   the server (`tls/ca.crt`). Do not copy private keys.
3. Create a separate test browser profile and import that public CA into the
   profile trust store only.
4. Open `https://formalys.test:18443` in that profile.

A verified `curl` check from the client, after the tunnel is up, is:

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert ./ca.crt \
  https://formalys.test:18443/api/context
```

The expected JSON is:

```json
{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}
```

## Restart, backup and stop

- After the machine restarts, run `./formalys-home start`. `init` is not
  required again.
- Stop the server before `backup`. The backup command refuses to copy a live
  database.
- `stop` will not signal a PID unless the process is owned by the current
  user and still matches the recorded start time, kit and instance identity
  of the update supervisor.

## Limits

- Synthetic data only. Do not load customer records, real credentials or EMU
  databases.
- Browser updates share the service Unix user with the web child. A person
  who can run code as that user can reach the update socket or change local
  state. Split identity is deferred.
- Rolling back from 0.32 to 0.31 uses the stopped CLI (`stop`, `rollback` or
  a 0.31 kit), not the browser.
- Default loopback only. Publishing the origin is a separate decision: follow
  [public access](../../docs/public-access.md), keep Cloudflare Access or
  Tailscale ACLs in front of it, and remember that anyone who reaches the
  sign-in page can try to sign in.
- One instance per state directory. The origin, instance and environment are
  stored at `init`. The origin changes only through `move-origin`. Two instances
  on one machine need separate state directories and listen ports.
- The CA private key is discarded after signing. `init` will not mint a
  replacement certificate. If the server certificate expires, keep a stopped
  backup and initialize a new `FORMALYS_HOME`.
- No TLS verification bypasses.
- `verify-backup` and `recover` require trusted stopped clean backups whose
  schema matches the sibling binary (no sidecars or extra files), match only the current `alice` designer key, do
  not overwrite existing `recovered/NAME` outputs, do not recover TLS or key
  files, and never activate a recovered database automatically. Activating a
  recovered copy restores roles, grants and keys as they were at backup time.
