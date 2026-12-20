# Formalys Home on Docker Compose (0.32.0)

> For 0.31 signed updates, offline bundles and rollback, follow the [upgrade guide](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#signed-updates-031-and-later). Installing a newer kit or image does not switch the selected version. For browser updates in 0.32, install the 0.32 kit, then grant access with `update-operator grant` as described below and in the [browser updates](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#browser-updates-032) guide.

**Browser updates (0.32)**
Install the 0.32 kit or image over the existing 0.31 data. While the service is stopped, select version 0.32 with the CLI. Then start the service and grant access to a local designer:

```bash
docker compose -p formalys-home exec -T formalys /opt/formalys/entrypoint.sh update-operator grant alice inventory
docker compose -p formalys-home exec -T formalys /opt/formalys/entrypoint.sh update-operator list
```

`grant` accepts only a principal that is a designer of that app. It binds the grant to the digest of the current key. The grant list starts empty. A designer with a grant uses the **Instance updates** panel to check, download or upload, and then Apply or Roll back. The updater runs under the same UID as the web service, so it does not stop code execution inside the web service. To roll back to 0.31, use the CLI while the service is stopped. The browser cannot do this.

This guide is self-contained. You do not need to open any other file to get started.

This kit runs **Formalys Home** with Docker Compose v2 on a Linux x86_64 machine that uses a rootful Docker Engine.

> **Status: DEV sandbox for synthetic data only.**
> This is not production hosting. It does not connect to EMU, it does not deploy anywhere, and it does not open ports to external networks.
> Do not use customer data, real data or real credentials.

---

## 1. Before you start

| What you need | How to check |
|---|---|
| Linux x86_64 | `uname -m` must print `x86_64` |
| Docker Engine (rootful) and Compose v2 | `docker compose version` |
| `curl` on the host (used for the health check and to fetch the CA) | `curl --version` |
| `ssh` (only when you connect from another machine) | `ssh -V` |

**Docker access is equivalent to root.** Give `docker` access only to trusted administrators.

The kit does not need Rust, Node or any extra libraries. It does not change system files such as `/etc/hosts` or the trust store.

---

## 2. Quick start

Always add `-p formalys-home` to every command in this guide (section 3 explains why). This value applies only to the `home` instance. For another instance, use `-p formalys-<instance>`, or leave out `-p` and run from inside that instance's kit folder (see section 5B). Never use `-p formalys-home` with the kit of another instance. It would recreate the `home` containers with that kit's settings.

**2.1 Enter the kit folder and start the service**

```bash
sha256sum -c formalys-compose-0.32.0-linux-x86_64.tar.gz.sha256
tar -xzf formalys-compose-0.32.0-linux-x86_64.tar.gz
cd formalys-compose-0.32.0-linux-x86_64
cp .env.example .env    # optional: without .env, the defaults apply (section 5A)
docker compose -p formalys-home up -d --build --wait
```

This command builds the image and creates the data volume if it does not exist. It then runs `./formalys-home init` (safe to repeat, never overwrites existing data), starts `formalys-web` and waits until the health check passes.

**2.2 Get the designer key**

```bash
docker compose -p formalys-home exec -T formalys ./formalys-home key
```

The command prints the key on screen. Copy it to a safe place, such as a password manager. **Do not paste it into chat, tickets or synced files**, and do not write it into a shared shell history.

**2.3 Get the public CA**

```bash
docker compose -p formalys-home exec -T formalys cat /data/home/tls/ca.crt > ca.crt
```

The `ca.crt` file is a public certificate only. It contains no private key.

**2.4 Run a verified HTTPS health check**

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert ./ca.crt \
  https://formalys.test:18443/api/context
```

The correct result is:

```json
{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}
```

If you set a different origin in `.env` (section 5A), use that name and port everywhere in this command. If the check fails, see section 10. Never use `curl -k` or `--insecure` to skip certificate checking.

**2.5 Open it in a browser (on the host itself)**

1. Add this line to the hosts file of the machine that runs the browser:
   ```text
   127.0.0.1 formalys.test
   ```
2. Create a separate browser profile for testing.
3. Import **only** `ca.crt` into that profile.
4. Open `https://formalys.test:18443` and sign in with the key from step 2.2.

---

## 3. Why you must keep the project name

If you do not set a name, Compose takes the project name from the folder name. It uses that name to name volumes, such as `<project>_state`.

- The service keeps its database, keys, TLS material and backups in a named volume called **`formalys-home_state`**. This is the project name `formalys-home` followed by the volume name `state` from `compose.yaml`.
- The project name is `formalys-<FORMALYS_INSTANCE>` (default `formalys-home`). You can set `FORMALYS_PROJECT` in `.env` if you want a different name. If you rename the folder, change `FORMALYS_PROJECT`, or run with a `-p` value that does not match the original, Compose may create a new, empty volume under a new name. Your data then looks lost, but it is still in the old volume.
- `-p formalys-home` still works for a single instance that uses the defaults. It keeps the volume name the same on every run, including after you upgrade the kit.
- If you run several instances on one machine, give each a unique `FORMALYS_INSTANCE`. Each kit then gets its own project and volume automatically. See section 5B.

Check the volume name with:

```bash
docker volume ls | grep formalys-home
```

If the list does not show `formalys-home_state`, stop and investigate before you do anything else.

---

## 4. Daily commands

Every command starts with `docker compose -p formalys-home` (for another instance, use `-p formalys-<instance>`).

| Task | Command | Notes |
|---|---|---|
| Start or rebuild | `up -d --build --wait` | Runs `init` safely. Never overwrites data. |
| Start again after a stop | `start` or `up -d --wait` | Also use this after a machine reboot if the container does not start on its own. |
| Check status | `ps` | Shows the health status of the `formalys` service. |
| View logs | `logs --tail=100 formalys` | Never paste logs that contain keys or tokens into chat. |
| Stop temporarily | `stop` | The volume stays intact. |
| Remove containers | `down` | The volume stays. Normal use continues as usual. |
| Print the key | `exec -T formalys ./formalys-home key` | See step 2.2. |
| Get the CA | `exec -T formalys cat /data/home/tls/ca.crt` | See step 2.3. |
| Move the origin (while stopped) | `run --rm --no-deps formalys move-origin <NEW>` | See section 5A.4. |
| Start the tunnel (optional) | `--profile tunnel up -d --wait` | See section 5A.3. |
| Verify a backup (while stopped) | `run --rm --no-deps formalys verify-backup <NAME>` | See section 8. Stop `formalys` first. |
| Prepare a recovery file (while stopped) | `run --rm --no-deps formalys recover <NAME>` | See section 8. It does not switch to the recovered file automatically. |

**Never use `down -v`.** It deletes all volumes, including the database, keys, TLS material and the backups stored there. You cannot recover them.

---

## 5. Access from another machine over SSH

By default the service listens on the host loopback (`127.0.0.1:18443`), so you need an SSH tunnel. The method is the same as for the native kit. For a public origin, see section 5A.

**On the host:** do nothing extra. The service is already listening.

**On the client machine:** open a tunnel.

```bash
ssh -L 127.0.0.1:18443:127.0.0.1:18443 USER@SERVER
```

Then follow these steps:

1. Add this line to the hosts file of the client machine:
   ```text
   127.0.0.1 formalys.test
   ```
2. Copy **only** `ca.crt` from step 2.3 to the client machine. Never copy any key.
3. Create a separate browser profile for testing and import only `ca.crt` into it.
4. Check the connection through the tunnel with this command. Point `--cacert` at the file you copied:
   ```bash
   curl --resolve formalys.test:18443:127.0.0.1 \
     --noproxy '*' \
     --cacert ./ca.crt \
     https://formalys.test:18443/api/context
   ```
5. Open `https://formalys.test:18443` in the profile you prepared.

Never open port 18443 to external networks. Never add extra port forwards. You can reach the service from the internet only as described in section 5A.

---

## 5A. Configure the origin, proxy mode and Cloudflare Tunnel (0.29.0)

The default is still `https://formalys.test:18443` on the host loopback. To use a public name such as `forms.example.com`, set it in `.env` **before you first start the service**. To change it later, see step 5A.4.

> **Status: still a DEV sandbox.** Anyone who can reach the URL sees the sign-in page. Always put Cloudflare Access or a Tailscale ACL in front of it. Use synthetic data only.

**5A.1 The `.env` file**

```bash
cp .env.example .env
```

| Variable | Default | Meaning |
|---|---|---|
| `FORMALYS_PROJECT` | `formalys-<FORMALYS_INSTANCE>` (commented out in `.env.example`) | The Compose project name, which prefixes the volume name (`<name>_state`). Set it only if you want a different name. Each kit on the same machine must have a unique name. |
| `FORMALYS_TUNNEL_METRICS_PORT` | `20241` | The `cloudflared` metrics port on loopback. If several instances run their own tunnel, give each a unique value. |
| `FORMALYS_INSTANCE` | `home` | The instance name. Use 1 to 48 characters. It starts with a-z, followed by a-z, 0-9, `_` or `-`. It is saved at first start and cannot be changed later. |
| `FORMALYS_ENV` | `DEV` | `DEV`, `UAT` or `PROD`. It is saved at first start and cannot be changed later. |
| `FORMALYS_ORIGIN` | `https://formalys.test:18443` | `https://HOST` or `https://HOST:PORT`. The host must be a lowercase DNS name with at least two labels (any TLD). Port 443 is not accepted: write the origin without a port instead. IP addresses are not accepted. A final label that is all digits is not accepted. |
| `FORMALYS_MODE` | `tls` | `tls` serves HTTPS with the Home certificate. `proxy` serves plain HTTP for a reverse proxy on the same machine. |
| `FORMALYS_LISTEN` | `127.0.0.1:18443` | `ADDR:PORT`, port 1024 or higher. You must set it when the origin has no port or a port below 1024. `proxy` mode accepts loopback only. |
| `TUNNEL_TOKEN` | placeholder | The Cloudflare Tunnel token. It is used only by the `tunnel` profile. **It is a secret. Never commit `.env`, and never put a real token in `.env.example`.** |

Home reads these values, including `FORMALYS_INSTANCE` and `FORMALYS_ENV`, and saves them in its data at first start. After that, the service uses the saved values. If a value in `.env` does not match the saved one, the service refuses to start and reports an error. This version has no command to change the mode or the listen address on existing data.

**5A.2 Proxy mode**

Set `FORMALYS_MODE=proxy` and `FORMALYS_LISTEN=127.0.0.1:18080`, then start the service as usual. Formalys runs `serve-proxy` and checks health with plain HTTP to the listen address, sending the origin name as `Host`. The proxy must pass the original `Host` through and let browsers reach it over HTTPS. Formalys does not trust `X-Forwarded-*` headers.

**5A.3 Cloudflare Tunnel (optional)**

1. In Cloudflare Zero Trust, create a tunnel and add a public hostname: `forms.example.com` pointing to the service `http://127.0.0.1:18080`.
2. In `.env`, set `FORMALYS_ORIGIN=https://forms.example.com`, `FORMALYS_MODE=proxy` and `FORMALYS_LISTEN=127.0.0.1:18080`, and add `TUNNEL_TOKEN`. Never commit the real value.
3. Start the service with the tunnel:
   ```bash
   docker compose -p formalys-home --profile tunnel up -d --wait
   ```
   The `cloudflared` container uses the image `cloudflare/cloudflared:2026.12.2` on the host network. It can reach `127.0.0.1:18080`, and no inbound port is opened.
4. **Set up Cloudflare Access** for `forms.example.com` and allow only the users who need it.
5. Test:
   ```bash
   curl -sS -H 'Host: forms.example.com' http://127.0.0.1:18080/api/context
   curl -sS https://forms.example.com/api/context
   ```
   The correct result is `{"env":"DEV","instance":"home","origin":"https://forms.example.com"}`.

Tailscale Serve, Caddy and the offline steps to move the origin are in [docs/public-access.md](../../docs/public-access.md).

**5A.4 Move the origin of existing data (`move-origin`)**

This command changes the saved origin, and only while the service is stopped. It revokes all sessions, but sign-in keys keep working. The mode and listen address do not change. If the host name changes in `tls` mode, the system creates a new CA and certificate, so fetch `ca.crt` again as in section 2.3. A backup made before the move still has the old origin. `verify-backup` and `recover` still accept it and print a note. A recovered copy must run `formalys-web origin-move` before you use it.

1. Stop the service and back up the data:
   ```bash
   docker compose -p formalys-home stop formalys
   docker compose -p formalys-home run --rm --no-deps formalys backup
   ```
2. Edit `.env` to `FORMALYS_ORIGIN=https://forms.example.com` (before or after the move command), then run the move command:
   ```bash
   docker compose -p formalys-home run --rm --no-deps formalys move-origin https://forms.example.com
   ```
3. Start the service:
   ```bash
   docker compose -p formalys-home up -d --wait
   ```
4. If the mode is `tls` and the name changed, fetch `ca.crt` again as in section 2.3, then test as in section 2.4 with the new origin.

During the move, `FORMALYS_ORIGIN` can be the old or the new origin. Before the next `up`, it must be the new origin. Otherwise the start is refused. Fix `.env` and try again.

The Compose health check runs `entrypoint.sh health`, which works in both `tls` and `proxy` mode. `cloudflared` exposes metrics only on `127.0.0.1:${FORMALYS_TUNNEL_METRICS_PORT}` (default `20241`).

---

## 5B. Several instances on one machine (0.30.0)

One machine can run several instances, such as DEV, UAT and PROD. Each instance has its own origin, listen port, data, keys, backups and tunnel.

- Make one copy of the kit folder per instance. Give each copy its own `.env`. Set `FORMALYS_INSTANCE`, `FORMALYS_ENV`, `FORMALYS_ORIGIN`, `FORMALYS_MODE` and `FORMALYS_LISTEN` so they differ from every other kit. If the instance runs its own tunnel, also set `FORMALYS_TUNNEL_METRICS_PORT` to a unique value.
- `FORMALYS_INSTANCE` and `FORMALYS_ENV` must be in every `.env`, because Compose always passes them into the container.
- The Compose kit uses the host network, so each kit needs its own `FORMALYS_LISTEN` port.
- Use a separate `TUNNEL_TOKEN` for each instance, or use one `cloudflared` with several ingress rules.
- The steps, example commands, checks and the pre-use checklist are in [docs/public-access.md](../../docs/public-access.md#several-instances-on-one-server-0300).

## 6. CA certificate and TLS

- During `init`, the system creates a temporary CA, signs a server certificate for `formalys.test`, and then **deletes the CA private key**.
- Only `ca.crt` (public) and `server.crt` / `server.key` (the server's own files) are kept. All of them live in the volume under `/data/home/tls/`.
- `server.key` is a secret. Never copy it out of the container or volume, and never put it in an image or in git.
- A machine that will trust this service must import only `ca.crt`, and only into a test browser profile. Never import any other file.
- The system does not renew certificates automatically. When the server certificate expires, the administrator decides whether to start a new instance with a new volume (see the limits in section 11).
- If `move-origin` changes the host name in `tls` mode, the system creates a new CA and certificate. Fetch `ca.crt` again and import it into the test profile again.
- Never disable certificate checking, whether with `curl -k`, `--insecure` or a browser switch.

---

## 7. Backup

Take a backup only while the service is stopped, so the database files stay consistent. The backup command refuses to run while the server is running.

**7.1 Stop the service**

```bash
docker compose -p formalys-home stop formalys
```

**7.2 Create the backup**

```bash
docker compose -p formalys-home run --rm --no-deps formalys backup
```

The output prints a line `backup: <path>`. The path is inside the volume, under `/data/home/backups/formalys-<UTC time>`. This is the same format as the native kit (the `backup` command did not change in 0.7.0). To verify a backup or prepare a recovery file from it, see section 8. Note that `verify-backup` and `recover` accept only a single-file backup with no sidecar files such as `-wal`, `-shm` or `-journal`. The backup schema must also match the running `formalys-web`: schema 9 for 0.19, schema 8 for 0.18, schema 7 for 0.17, and schema 6 for 0.13 to 0.16.

**7.3 Start the service again**

```bash
docker compose -p formalys-home up -d --wait
```

**7.4 Copy the backup out of the volume (recommended)**

A backup that stays in the same volume is lost together with the volume. Copy it to another machine or another disk.

```bash
umask 077
mkdir ./offhost-backup
docker compose -p formalys-home cp formalys:/data/home/backups/. ./offhost-backup/
```

Move the copy to a safe place off the machine. This command has not been tested on a real Docker Engine.

This copy holds only the SQLite database and its companion files. It has no certificates or key files. To be able to restore the whole system, stop the service and keep a separate, encrypted copy of the whole `/data/home` directory. Never send keys through chat or store them in Git.

**Cautions**

- A backup file holds the database and may hold keys or sensitive metadata. Store it with restricted permissions (`0600` / `0700`), and never add it to git.
- Take a backup before every upgrade, and before you delete or move the service.
- There are no automatic backups. The administrator must set a schedule.

---

## 8. Verify a backup, prepare a recovery file (0.7.0), and restore or roll back

Since version **0.7.0**, the Compose entrypoint passes the commands `verify-backup <NAME>` and `recover <NAME>` to `./formalys-home`. They check and prepare the database file offline. They work only on a **trusted stopped backup** of synthetic data in a private state, which means a backup made while the service was stopped.

### 8.1 Conditions and backup name format

- Home must already be initialized, and the service **must be stopped**. The command takes the launcher lock. It refuses to run if the server is running, if a live PID exists, or if the saved listen port (default `127.0.0.1:18443`) is in use.
- `<NAME>` must be **only the folder's basename** under `/data/home/backups/`, in the format `formalys-YYYYMMDDTHHMMSSZ`. A `-<number>` suffix is allowed, for example `formalys-20261219T060000Z` or `formalys-20261219T060000Z-12345`. The system rejects any path that contains `/`, `..` or a symlink.

```bash
docker compose -p formalys-home stop formalys
docker compose -p formalys-home run --rm --no-deps formalys verify-backup formalys-20261219T060000Z
docker compose -p formalys-home run --rm --no-deps formalys recover formalys-20261219T060000Z
```

### 8.2 What `verify-backup <NAME>` and `recover <NAME>` do

- **`verify-backup <NAME>`**: checks only the file `/data/home/backups/<NAME>/formalys.db`. It copies the file to a private temporary file and checks it with the Python 3 standard library (`sqlite3`). It rejects the backup if it finds any of these:
  - a symlink, an irregular file, or a foreign file;
  - SQLite sidecar files (`-wal`, `-shm`, `-journal`);
  - a corrupt database (`integrity_check` or `foreign_key_check` fails);
  - a schema that does not match the running `formalys-web` (schema 9 for 0.19, schema 8 for 0.18, schema 7 for 0.17, and schema 6 for 0.13 to 0.16);
  - missing tables (`web_identity`, `forms`, `principals`, `sessions`, `events`, `records`, `catalogs`, `import_previews`, `form_history` and, in schema 6, `saved_views`);
  - a current form that does not match `form_history`;
  - a Home identity that does not match (`home`, `DEV` and the saved origin, default `https://formalys.test:18443`);
  - a digest of the `alice` key (`designer`, `inventory`) that does not match the **current key** (`/data/home/alice-designer.key`).

  The command **does not modify** the source backup file or the live database. It does not print secrets or raw database content to the log.
- **`recover <NAME>`**: runs every check that `verify-backup <NAME>` runs. It then creates a new, cleaned database file **only at** `/data/home/recovered/<NAME>/formalys.db` (permissions `0600` inside a private `0700` directory).
  - **No overwrite**: it refuses to run if `/data/home/recovered/<NAME>` already exists.
  - **Clears temporary data in the recovered copy only**: it empties the `sessions`, `import_previews` and `change_previews` tables, so old sessions and previews cannot come back.
  - **Keeps the core data**: it keeps `records`, `events`, permissions and roles (`principals` and grants), `forms`, `catalogs`, `form_history` and `saved_views` exactly as they were when the backup was made.
  - **It does not modify** the source backup, it does not touch the live database, and it **does not activate the copy automatically**.

### 8.3 Restored-permission risks and key limits

- **Restored roles and grants risk**: the recovered file keeps the `principals` table as it was at backup time. This includes `role`, `app_admin` rights, a viewer's `editor` right and key digests. If you switch the recovered file into use, **user keys, app-admin rights or viewer edit rights that were revoked, reduced or rotated after the backup time take effect again.** The `sessions` and `import_previews` tables are cleared, so everyone must sign in again and make new previews. But an old key that is still in the backup can sign in again as soon as you activate the file. After activation, the administrator must review the user list and permissions at once, and revoke or reissue keys as needed.
- **Must match the current key**: both commands check against the current `/data/home/alice-designer.key`. They reject a backup from another volume or instance, from before the state was recreated, or from before the `alice` key changed.
- **Only clean, trusted stopped backups**: use these commands only on private backups of synthetic data made while the service was stopped. Never use them on SQLite files from an untrusted source. They do not support hot backups, backups whose schema does not match the running `formalys-web`, or backups that have sidecar files (`-wal`, `-shm`, `-journal`).
- **Schema 5 backups with the 0.13 and 0.14 kits**: the 0.13 and 0.14 kits do not accept a schema 5 backup and report `database is not schema version 6`. Choose one of two options. (a) Use the 0.12 kit to run `verify-backup` and `recover` on that backup, switch to the recovered file as in section 8.4, check permissions as in section 8.3, and then start the service with 0.13 or 0.14, which upgrades it to schema 6. Or (b) stop the service, create a new backup with the `backup` command, and start the service with 0.13 or 0.14 directly on the existing database. That upgrades it to schema 6 at first start.
- **Database only**: the commands do not check or restore the TLS certificate files (`tls/ca.crt`, `tls/server.crt`, `tls/server.key`) or the key file `alice-designer.key`.

### 8.4 Manual activation and rollback

Use this when the administrator decides to activate the file from `/data/home/recovered/<NAME>/formalys.db`, or needs to roll data or the version back. Switching files overwrites all current data saved after the backup.

1. Stop the service: `docker compose -p formalys-home stop formalys`
2. Keep a copy of the whole current state before you restore. This method works only with the original volume, whose keys and certificates still match the database.
3. As the data owner (UID/GID 10001), move `formalys.db`, plus any `-wal`, `-shm` and `-journal` files, out of `/data/home` into a new backup directory. Then copy the recovered file `/data/home/recovered/<NAME>/formalys.db` (or, for a rollback to an earlier version, the file from the same backup) to `/data/home/formalys.db`. Set the file permissions to `0600` and check the owner before you start the service. Never mix sidecar files from the old database with the recovered file.
4. To roll back the version, bring back the older package and rebuild (see section 9). **Never open a database that a newer version has already opened with an older version.** Always restore a backup first.
5. Start the service: `docker compose -p formalys-home up -d --build --wait`. Check it as in step 2.4. Then review user roles, permissions and keys at once, as in section 8.3.

---

## 9. Upgrading inside Docker

This kit does not move data from the native kit into Docker. It does upgrade the schema in the volume when it opens a supported database. When you upgrade the binary, the administrator must follow this order:

1. Read the release notes and the CHANGELOG of the new version to see whether the schema changes.
2. Stop the service and take a backup as described in section 7. Do this every time, even if you are not sure the schema changes.
3. Keep the old kit (the whole folder or an archive) for rollback.
4. Unpack the new kit, put the new `formalys-web` in place as the package describes, and run:
   ```bash
   docker compose -p formalys-home up -d --build --wait
   ```
5. Check health as in step 2.4 and sign in with the same key.
6. Keep the backup until you confirm that the Home instance works normally.

**Upgrading from 0.28 to 0.29** does not change the schema (it stays web schema 10). Existing data that has no config file uses the same defaults as before. Stop the service and back up first. Then replace the files in the kit with the 0.29 kit. You do not need to edit the volume. To change the origin, use section 5A.4.

**Upgrading from 0.29 to 0.30** does not change the schema (it stays web schema 10) and needs no volume edits. An existing `config` file with no `instance` and `env` lines is read as `home` and `DEV`, and it is not overwritten when the service starts. You can keep your existing `.env`. `FORMALYS_PROJECT=formalys-home` works if it is set. If it is not set, the default for the `home` instance is `formalys-home` as well. Do not change the project name or `FORMALYS_INSTANCE` of an existing kit, because Compose would use a new, empty volume. Stop the service and back up first. Then replace the files in the kit with the 0.30 kit.

**Upgrading from 0.18 to 0.19**: when you first open the database with the 0.19 binary, the system upgrades schema 8 to 9 in a single transaction. Core bindings and each app's data stay intact. Before you upgrade, stop the service and keep a backup together with the 0.18 Compose kit. Use the 0.18 kit to verify and restore backups made before the upgrade. After you check the apps in the 0.19 kit, create and verify a new backup. To roll back an app's Core version in 0.19, use the administrator's preview and apply commands.

**Upgrading from 0.17 to 0.18**: when you first start the service with the 0.18 image, the database upgrades from schema 7 to 8 in a single transaction. Existing forms keep working separately until an administrator binds them to a core. They keep their field IDs, data, history, saved views and permissions. Keep a backup taken before the upgrade and the 0.17 Compose kit for restoring. After you check the data, create a new backup for the 0.18 kit.

**Upgrading from 0.16 to 0.17**: when you first start the service with the 0.17 image, the database in the existing volume upgrades from schema 6 to 7 in a single transaction. Keep a backup made while the service was stopped, and keep the 0.16 Compose kit, for rollback. Use the 0.16 kit with `verify-backup` and `recover` for backups made before the upgrade. After you check the data, create a new backup for the 0.17 kit.

**0.16.0 keeps web schema 6.** A `DEV` designer can make compatible edits to a form that already has records: rename a field, make a required field optional, add options to the end of a choice field, and add optional fields at the end. Existing records get an empty value in the new columns. Incompatible changes are still rejected with `409`. There is no database migration, and the existing `formalys-home` launcher works without any command changes.

**0.15.0 keeps web schema 6.** It adds viewer lifecycle management on the App Admin page for app-admins in `DEV`, through `POST /api/members/manage`. An app-admin can create a viewer (the key is shown once), rotate a key (which signs the viewer out of their sessions at once) and delete a viewer. It uses the existing `principals` / `sessions` / `import_previews` tables, and there is no database migration. It uses the existing `formalys-home` launcher and entrypoint without any command changes. When you upgrade from 0.14.0, you can follow steps 1 to 6 above directly.

**0.14.0 keeps web schema 6.** It adds CSV import of record data on the Records page, with a preview before you confirm. It uses the existing `import_previews` table, and there is no database migration. It uses the existing launcher without any command changes. When you upgrade from 0.13.0, you can follow steps 1 to 6 above directly. If you upgrade from 0.12.0 straight to 0.14.0, the database upgrades from schema 5 to schema 6 at first start, just as it does with 0.13.0.

**0.13.0 moves schema 5 to schema 6** by adding an empty `saved_views` table. A database at schema 0, 3 or 4 passes through schema 5 to 6 in a single upgrade. Record data, catalogs, form history and keys do not change. When you upgrade from 0.12, follow steps 1 to 6 above. After 0.13 or 0.14 has opened the file, never open it with 0.12 again.

**The Compose kit does not share data with the native kit.** The native kit keeps its data in `$HOME/.local/share/formalys-home`. This kit keeps its data in a Docker volume. Moving data from native to Compose (or the other way) is a separate offline task that the administrator decides on. This kit does not automate it.

---

## 10. Basic troubleshooting

| Symptom | What to check |
|---|---|
| `up --wait` times out, or the container is not healthy | Run `ps`, then `logs --tail=200 formalys`. Check whether another program on the host already uses port 18443 (`ss -ltnp | grep 18443`). |
| `curl` reports an invalid certificate | Use the `ca.crt` fetched from the current container, not a file from another kit. Make sure `--resolve` matches the name `formalys.test:18443`. |
| The browser says the site is not trusted | Check that you imported only `ca.crt` into the test profile, and that hosts has the line `127.0.0.1 formalys.test`. |
| Data is missing or the key does not match | Check that `-p formalys-<instance>` matches the kit (`formalys-home` for `home`), and that `docker volume ls` shows exactly one `formalys-<instance>_state` per instance. Never create a new volume on top of it yourself. |
| `up` reports that the origin or mode does not match the saved one | The value in `.env` does not match the saved value. Edit `.env` to match the original, or move the origin as in section 5A.4. |
| The service is not running after a machine reboot | Run `docker compose -p formalys-home up -d --wait` (you do not need to run `init` again). |

---

## 11. Security and limits

**Access scope**
- The service uses `network_mode: host` and has no `ports:` that open to the network. By default it listens on `127.0.0.1:18443`. You can change this only through `FORMALYS_LISTEN`, as in section 5A.
- TLS checking is never disabled on any path.
- You can reach the service from outside only through an SSH tunnel (section 5) or a public origin (section 5A). A public origin is still a DEV sandbox, so put Cloudflare Access or a Tailscale ACL in front of it.
- The `.env` file and `TUNNEL_TOKEN` are secrets. Never commit them, and never paste them into chat.

**Secrets and the build context**
- The `.dockerignore` file and the allowlist build context keep key files, the database, certificates and backups out of the image.
- The designer key is printed only by the `key` command. It is never written to a log.
- Never put `server.key`, the designer key, any private key or any backup in git, tickets, chat or synced files.

**Permissions and data separation**
- The container runs as the `nonroot` user. The `state` volume is prepared so that this UID owns it, through copy-up when the volume is first created.
- Docker access (the `docker` group) is equivalent to root. Anyone who can reach the machine this way can read all the data in the volume.
- Data is not encrypted at rest, so the machine's administrator can always access it.
- This system does not protect against tampering by the machine's own owner.

**Limits**
- Use synthetic data only.
- Each host supports one Home instance per fixed origin and port.
- There is no EMU connection, no external deploy, and no alerting or monitoring.
- There is no automatic data migration from the native kit, and no automatic certificate renewal.
- Since 0.10.0, the Report page in Records has a Summary section that shows the counts of choice and checkbox field values as a bar chart. It is for synthetic data only, and it is not saved in the browser.
- Since 0.16.0, a `DEV` designer can save compatible form edits while records exist: rename a field, make a required field optional, add options to the end of a choice field, and add optional fields at the end. Deleting, reordering, changing the type, making a field required, or editing existing options is still rejected with `409`.
- Since 0.15.0, an app-admin in `DEV` can manage the viewer lifecycle on the App Admin tab (create a viewer with a one-time key, rotate a key and sign the viewer out at once, delete a viewer) through `POST /api/members/manage`. `UAT` and `PROD` still show the member table read-only. This still uses web schema 6.
- Since 0.14.0, the Transfer panel on the Records page can import record data from a CSV file in two steps (Preview, then Apply). It only appends new rows and never overwrites existing data. It is limited to 100 rows and 24,000 bytes. Only a `DEV` designer, or a `DEV` viewer who has edit rights, can use it. This still uses web schema 6.
- Since 0.13.0, the Records list has **Views**, which recall saved views (search, sort and value filter). Only a `DEV` designer can save or delete views. The limit is 20 views per app, and views are not included in export or import files.
- Since 0.12.0, you can filter the Records list by the value of a choice or Yes/No field. Click a value in the Report page summary, and the Report list and the CSV file show only that value.
- Since 0.11.0, you can click a column header in the Records list to sort the data. The Report page and the CSV file use the same order and search as the list on screen.
- `verify-backup` and `recover` work only on trusted stopped backups. The schema must match the running `formalys-web` (for example schema 9 for 0.19, schema 8 for 0.18, schema 7 for 0.17, and schema 6 for 0.13 to 0.16), and there must be no sidecar files. The backup must match the current `alice` key. They never overwrite an existing result in `/data/home/recovered/<NAME>`, they do not restore TLS files or keys, and they do not activate the copy automatically.
- Switching to a recovered file rolls roles, permissions and user keys back to the backup time. You must review the users and revoke any permissions that changed since then.

---

## 12. Verification status

The 0.30.0 test suite covers `scripts/test-home.sh` (UAT and PROD running together on synthetic data, reading 0.29 config and state with no config, keeping the existing instance name when `init` runs again without `FORMALYS_INSTANCE`, and rejecting the state of another instance), `scripts/test-compose.sh` (static package checks and a staged run of two instances side by side) and `scripts/test-recovery.sh` (backups of an instance that is not `home`). The results of the 0.30.0 run are in the release notes. It has not been tested on a real Docker Engine, with a real Cloudflare Tunnel, or in a real browser.

At the 0.30.0 release, these tests passed: `scripts/test-home.sh` (including UAT and PROD running together), `scripts/test-recovery.sh`, and `scripts/test-compose.sh` as a static check plus a two-instance run through the entrypoint without Docker. At the 0.29.0 release, these tests passed on synthetic data: `scripts/test-home.sh` (including proxy mode and move-origin with the real package), `scripts/public-origin-smoke.py`, `scripts/test-recovery.sh`, and the parts of `scripts/test-compose.sh` that do not need Docker (checksum, structure and the 9-file list). The test machine has no Docker Engine, so `docker compose config`, a real container run, a real Cloudflare Tunnel and a real browser test were not run.

From 0.32.0, CI also runs the kit on a real Docker Engine (`compose-live` in `.github/workflows/ci.yml`): start, `versions`, an offline update through `update-fetch --file -`, `update-apply` and restart.

At the 0.7.0 release, checks in an environment with no Docker daemon covered `scripts/test-recovery.sh` (testing `verify-backup` and `recover` of `formalys-home` in a private temporary directory), testing the entrypoint from a directly staged path, and checking `docker compose config`. The tests of `docker compose up`, `run` (`backup`, `verify-backup`, `recover`) and `scripts/test-compose.sh` on a machine with a real Docker Engine were not run in that round. Before real use, always do these steps on a test machine first.

---

## 13. Build the kit from source

This section is for developers who build the package themselves. The root `README.md` has the command details.

- You need `formalys-web` as a static Linux x86_64 binary, built from source with `--locked`.
- Run `scripts/package-compose.sh BINARY VERSION OUTPUT_DIR` to create the file `formalys-compose-VERSION-linux-x86_64.tar.gz` and its checksum. The archive holds `compose.yaml`, `Dockerfile`, `.dockerignore`, `.env.example`, `entrypoint.sh`, `README.md`, `LICENSE`, `formalys-home`, `formalys-web`, `formalys-runner.py`, `build-info.json` and `release-keys/`.
- Run `scripts/test-compose.sh ARCHIVE` to check the package, and `scripts/test-recovery.sh BINARY` to check the `verify-backup` and `recover` commands before you use them.
- Never put binaries or state built on a development machine into git.
