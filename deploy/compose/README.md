# Install Formalys with Docker Compose

Use the Compose kit on a Linux amd64 host with Docker Engine and Docker
Compose v2. Unpack the kit and check it before you run anything:

```bash
sha256sum -c formalys-compose-VERSION-linux-x86_64.tar.gz.sha256
tar -xzf formalys-compose-VERSION-linux-x86_64.tar.gz
cd formalys-compose-VERSION-linux-x86_64
```

Compare the kit's SHA-256 with the value in the release's signed
`manifest.json`, and verify that manifest with its `manifest.sig` and the public
key you obtained through a trusted channel. The command prints
`Signature Verified Successfully` when the check passes:

```bash
openssl pkeyutl -verify -rawin -pubin -inkey PUBLIC_KEY.pem -in manifest.json -sigfile manifest.sig
```

## Contents

- [Start your instance](#start-your-instance)
- [Back up and recover](#back-up-and-recover)
- [Apply an offline update](#apply-an-offline-update)

## Start your instance

Copy the example settings and fill them in:

```bash
cp .env.example .env
```

In `.env`, set:

- `FORMALYS_INSTANCE`: the instance name (lowercase letters, digits, `_` or `-`).
- `FORMALYS_ENV`: `DEV`, `UAT` or `PROD`. Use `PROD` for real business data.
- `FORMALYS_ORIGIN`: the HTTPS address users open, such as
  `https://formalys.test:18443`.
- `FORMALYS_LISTEN`: the address Formalys listens on, such as
  `127.0.0.1:18443`. The kit uses host networking, so this address belongs to
  the Docker host itself. `127.0.0.1` accepts connections from that computer
  only. A reverse proxy or tunnel on the same computer can reach it there.
- `FORMALYS_OWNER_EMAIL`: the address of the first owner.

For a reverse proxy, set `FORMALYS_ORIGIN` to the public HTTPS address and
configure the proxy to connect to Formalys over HTTPS, trusting the public CA
described below.

Set `FORMALYS_TRUSTED_PROXY` and `FORMALYS_CLIENT_ADDRESS_HEADER` only when a
reverse proxy or tunnel connects to Formalys. The first is the address or range
the proxy connects from, such as `127.0.0.1/32`. The second is the header that
carries the visitor's address: `cf-connecting-ip` or `x-forwarded-for`. Set both
or neither. Leave them empty otherwise. A wrong value lets visitors fake the
address they appear to come from. The web server accepts these settings only
from a build that includes them; this kit passes them only when they are set.

The Compose project and its volume are named after the instance. A new
instance needs a new name, so it never reuses an older volume.

Choose one way to create the owner account.

**One-time setup code.** Set `FORMALYS_SETUP_CODE=1` in `.env`, then:

```bash
docker compose up -d --build --wait
docker compose stop formalys
docker compose run --rm --no-deps formalys setup-code
docker compose up -d --wait
```

`setup-code` prints a fresh code in your terminal. Enter it in the browser to
claim the owner account.

**Owner password file.** Create the file without typing the password into
shell history. The container runs as UID 10001, so that user must own the file,
and its permissions must be private:

```bash
(umask 077; read -rsp 'Owner password: ' password; printf '%s\n' "$password" > owner-password; printf '\n')
sudo chown 10001:10001 owner-password
```

Set `FORMALYS_PASSWORD_FILE=/run/formalys-owner-password` in `.env` and
create `compose.override.yaml` with the following mount:

```yaml
services:
  formalys:
    volumes:
      - ./owner-password:/run/formalys-owner-password:ro
```

Run `docker compose up -d --build --wait`. Once the owner can sign in,
remove the `FORMALYS_PASSWORD_FILE` setting and the `compose.override.yaml` mount,
delete the host password file, and run `docker compose up -d --wait` again.

Export the public CA and trust it on the browser machine through a trusted
channel. Resolve the origin hostname on that machine. For local use on the
Docker host, you can map `formalys.test` to `127.0.0.1` in `/etc/hosts`
(run the edit with `sudo`).

```bash
docker compose cp formalys:/data/home/tls/ca.crt ./formalys-ca.crt
docker compose ps
docker compose logs formalys
```

Open the configured HTTPS URL. Enter the one-time code to claim the instance,
or sign in directly with the provisioned owner password.

## Back up and recover

For browser backups, same-instance restore and what a backup holds, see [Backups and restore](../../docs/backups.md).

Stop the service before using a one-off maintenance command against the
same volume. `backup` prints a line `backup: PATH`. `BACKUP_NAME` is the last
part of that path.

```bash
docker compose stop formalys
docker compose run --rm --no-deps formalys backup
docker compose run --rm --no-deps formalys verify-backup BACKUP_NAME
docker compose run --rm --no-deps formalys recover BACKUP_NAME
docker compose up -d --wait
```

`recover` writes a checked copy inside the volume and leaves the live
database unchanged.

A backup set holds the database, configuration, attachments (`files/`),
archived documents (`archive/`) and installed fonts (`fonts/`), and never a key
or the Google Fonts API key. Its `manifest.json` names the
keys it needs: `key_id` and `field_key_id` (the key for encrypted fields,
`null` when the instance has none). Sets made by 1.2 or earlier are format 1:
they are still read, but they do not include the archive or fonts, and the
commands warn when the database lists archived documents or installed fonts. Make a new backup on the source
instance in that case.

To move a backup off the volume, archive it from the stopped instance. The
archive keeps the private permissions. Keep it private.

```bash
docker compose stop formalys
(umask 077; docker compose run --rm --no-deps -T --entrypoint tar formalys \
  -C /data/home/backups -cf - BACKUP_NAME > formalys-backup.tar)
docker compose up -d --wait
```

The keys are exported separately: `formalys.key` and, when the instance has a
field key, `formalys.key.fields`. Without them a restore is refused. The
container writes them as UID
10001, so the export folder must be writable by that user. Create it once with
`sudo`:

```bash
mkdir -m 700 private-transfer
sudo chown 10001:10001 private-transfer
docker compose run --rm --no-deps -v "$PWD/private-transfer:/transfer" formalys \
  key-export --file /transfer/formalys.key
sudo sh -c 'chown "$SUDO_USER" private-transfer/formalys.key*'
```

Move `formalys-backup.tar` and the `private-transfer/formalys.key*` files to the
new machine separately.

To restore on a different machine, use a new project and volume:

1. On the new machine, unpack the Compose kit of the same version and copy
   `.env.example` to `.env`. Fill in the **same** instance name, environment,
   origin and owner email as the original server. Leave the password file and
   setup code unset.
2. Build the image with `docker compose build`.
3. Unpack the backup with `tar -xpf`, keeping its permissions, into
   `private-backups/`. Place the key files in `private-transfer/`
   (`formalys.key`, and `formalys.key.fields` if there is one) and set
   `chmod 600` on them.
4. The container runs as UID 10001 and must be able to read both folders:

```bash
mkdir -p private-backups private-transfer
tar -xpf formalys-backup.tar -C private-backups
sudo chown -R 10001:10001 private-backups private-transfer
docker compose run --rm --no-deps -v "$PWD/private-transfer:/transfer:ro" formalys \
  key-import /transfer/formalys.key
docker compose run --rm --no-deps -v "$PWD/private-backups:/backups:ro" formalys \
  restore /backups/BACKUP_NAME
docker compose up -d --wait
```

`key-import` takes `formalys.key.fields` when it is beside `formalys.key`, and
prints the key IDs. Compare them with `key_id` and `field_key_id` in
`private-backups/BACKUP_NAME/manifest.json`. Only IDs are printed, never a key.
`restore` refuses a wrong or missing key before it creates anything; run
`key-import` again with the right files.

At cutover, stop the source before serving users on the destination and
point the origin hostname at the destination. Trust the new public CA,
then sign in with the owner password. Existing sessions have ended and
SSO is off.

## Apply an offline update

```bash
docker compose stop formalys
docker compose run --rm --no-deps -v "$PWD/updates:/updates:ro" formalys \
  update-fetch --file /updates/RELEASE.tar.gz
docker compose run --rm --no-deps formalys update-apply VERSION
docker compose up -d --wait
```

`docker compose run --rm --no-deps formalys update-delete VERSION` deletes a
staged version that is no longer needed.

Browser updates and rollbacks require signed releases. To allow them, run
`docker compose run --rm --no-deps formalys update-operator grant` once on the
host. Run it again after ownership is transferred.

### Images before 1.1.1

These images have no CA certificates, so they cannot check for or download a
release. An update changes the server inside the volume, not the image, so
replace the image once.

If you build from the kit (`FORMALYS_IMAGE` is empty), add `ca-certificates` to
the `apt-get install` line of the `Dockerfile`, then run:

```bash
docker compose up -d --build --wait
```

If `FORMALYS_IMAGE` names a published image, set it in `.env` to the version
that is running now. **Settings → Updates** shows it as **Current version**. For
1.2.1:

```bash
FORMALYS_IMAGE=ghcr.io/emu479p01/formalys:v1.2.1
```

Then replace the container. The data stays in the volume:

```bash
docker compose pull formalys
docker compose up -d --no-build --wait formalys
```

If the running version is older than 1.1.1, use the newest release instead: set
`FORMALYS_IMAGE=ghcr.io/emu479p01/formalys:vVERSION`. The new image does not
change the selected version by itself, so apply the same `VERSION` too:

```bash
docker compose pull formalys
docker compose stop formalys
docker compose run --rm --no-deps formalys update-apply VERSION
docker compose up -d --no-build --wait formalys
```

From 1.2.1, the Updates page shows these commands when the certificates are
missing. With an image of 1.2.1 or later, the update log holds the reason for
each failed download:

```bash
docker compose exec formalys tail -n 20 /data/home/log/update.log
```
