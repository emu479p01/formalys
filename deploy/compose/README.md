# Install Formalys with Docker Compose

Use the Compose kit on a Linux amd64 host with Docker Engine and Docker
Compose. Verify the release against a trusted signing key and compare the
kit's SHA-256 checksum with the signed manifest before unpacking.

## Start your instance

Copy `.env.example` to `.env` and enter the instance name, environment
(`DEV`, `UAT` or `PROD`), HTTPS origin and owner email. The kit uses host
networking. The default loopback listener is reachable from the Docker host.
To use a reverse proxy, set the public HTTPS origin and configure the proxy
to connect to Formalys over HTTPS with its public CA.

For one-time code provisioning, set `FORMALYS_SETUP_CODE=1`. Initialize the
container, stop it, and retrieve a fresh code in your private terminal.

```bash
docker compose up -d --build --wait
docker compose stop formalys
docker compose run --rm --no-deps formalys setup-code
docker compose up -d --wait
```

For password provisioning, create a file without entering the password in
shell history. Its owner must be the container's service user (UID 10001)
and its permissions must be private. On a standard Linux Docker host:

```bash
(umask 077; read -rsp 'Owner password: ' password; printf '%s\n' "$password" > owner-password; printf '\n')
sudo chown 10001:10001 owner-password
```

Set `FORMALYS_PASSWORD_FILE=/run/formalys-owner-password` in `.env` and
create `compose.override.yaml` with the following mount.

```yaml
services:
  formalys:
    volumes:
      - ./owner-password:/run/formalys-owner-password:ro
```

Run `docker compose up -d --build --wait`. Once the owner can sign in,
remove the password setting and mount, remove the host password file, and
run `docker compose up -d --wait` again.

Export the public CA and trust it on the browser machine through a trusted
channel. Resolve the origin hostname on that machine. For local use on the
Docker host, you can map `formalys.test` to `127.0.0.1`.

```bash
docker compose cp formalys:/data/home/tls/ca.crt ./formalys-ca.crt
docker compose ps
docker compose logs formalys
```

Open the configured HTTPS URL. Enter the one-time code to claim the instance,
or sign in directly with the provisioned owner password.

## Back up and recover

Stop the service before using a one-off maintenance command against the
same volume. Replace `BACKUP_NAME` with the name printed by `backup`.

```bash
docker compose stop formalys
docker compose run --rm --no-deps formalys backup
docker compose run --rm --no-deps formalys verify-backup BACKUP_NAME
docker compose run --rm --no-deps formalys recover BACKUP_NAME
docker compose up -d --wait
```

A backup is a private directory. To transport it off the named volume,
archive it from a stopped instance. Keep the archive private and preserve
permissions when unpacking it. Export the encryption key separately into a
private directory writable by UID 10001.

```bash
docker compose stop formalys
(umask 077; docker compose run --rm --no-deps -T --entrypoint tar formalys \
  -C /data/home/backups -cf - BACKUP_NAME > formalys-backup.tar)
docker compose run --rm --no-deps -v "$PWD/private-transfer:/transfer" formalys \
  key-export --file /transfer/formalys.key
docker compose up -d --wait
```

To restore on a different machine, use a new project and volume. Mount the
unpacked backup and separately transferred key read-only, with private
permissions and ownership accessible to UID 10001.

```bash
docker compose run --rm --no-deps -v "$PWD/private-transfer:/transfer:ro" formalys \
  key-import /transfer/formalys.key
docker compose run --rm --no-deps -v "$PWD/private-backups:/backups:ro" formalys \
  restore /backups/BACKUP_NAME
docker compose up -d --wait
```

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

Browser updates and rollbacks require signed releases. After owner transfer,
grant the new owner browser update access from the host using
`docker compose run --rm --no-deps formalys update-operator grant`.
