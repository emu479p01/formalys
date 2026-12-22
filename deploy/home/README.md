# Install Formalys Home

Use the Home kit on a Linux x86-64 machine with Python 3, OpenSSL, curl and
`flock` from util-linux. Verify the release manifest using a signing key you
obtained through a trusted channel. Compare the kit's SHA-256 checksum with
the signed manifest before unpacking it.

## Start your instance

From the folder you unpacked, run these commands. Use the same
`FORMALYS_HOME` every time you open a new terminal.

```bash
export FORMALYS_HOME="$HOME/.local/share/formalys-records"
./formalys-home init
./formalys-home start
./formalys-home status
```

`FORMALYS_HOME` must be a directory whose parent folder this user can write,
because `init`, `key-import` and `restore` create working folders beside it.
For example, `/var/lib/formalys/home` works when `/var/lib/formalys` belongs to
the service user. A volume mounted directly at `FORMALYS_HOME` does not work.
`init`, `key-import` and `restore` refuse a parent they cannot write and say so.

Choose a name, an environment (`DEV`, `UAT` or `PROD`), an HTTPS origin
and the owner email address. For local use, choose a hostname with an explicit
port above 1023, such as `https://formalys.test:18443`. If your origin uses
port 443 implicitly, set `FORMALYS_LISTEN` to the local address and port
before initializing. A reverse proxy connects to Formalys over HTTPS and
trusts its CA.

On the machine running your browser, arrange for the origin hostname to
resolve to the machine serving Formalys. For a local install, you can map
`formalys.test` to `127.0.0.1`. Trust the public CA certificate at
`$FORMALYS_HOME/tls/ca.crt`, obtained from your own server through a trusted
channel. Open the configured HTTPS URL and sign in with your owner password,
or claim the owner account using the displayed one-time setup code. SSO is
optional and can be configured by the owner after installation.

Check status with `./formalys-home status`. Server and update logs live in
`$FORMALYS_HOME/log/`.

For unattended installation, set the instance options and pass a password
file owned by the account running Formalys. To create one without putting the
password in shell history, enter it at the prompt below.

```bash
(umask 077; read -rsp 'Owner password: ' password; printf '%s\n' "$password" > owner-password; printf '\n')
chmod 600 owner-password
./formalys-home init --unattended --instance records --env DEV \
  --origin https://formalys.test:18443 --owner-email owner@example.test \
  --password-file ./owner-password
rm owner-password
```

## Back up and restore

Stop the service before making or verifying a backup. Replace
`BACKUP_NAME` with the last part of the path printed by `backup`.

```bash
./formalys-home stop
./formalys-home backup
./formalys-home verify-backup BACKUP_NAME
./formalys-home key-export --file /private/transfer/formalys.key
./formalys-home start
```

Copy the verified backup directory off the server. Transfer the exported key
separately and keep it private. The backup includes the database,
configuration and attachments. Provider client secrets and the old TLS
certificate and key stay on the source server.

On the destination, unpack a verified compatible kit and choose an empty
private state directory. Preserve the backup's directory and file
permissions and make the transferred key readable only by the destination
operator.

```bash
export FORMALYS_HOME="$HOME/.local/share/formalys-records"
./formalys-home key-import /private/transfer/formalys.key
./formalys-home restore /private/backups/BACKUP_NAME
./formalys-home start
./formalys-home status
```

For cutover, stop the source before serving users from the destination.
Route the hostname to the destination and trust its new public CA. Sign in
with the owner password. All restored sessions have ended and SSO is off.
The `recover BACKUP_NAME` command instead prepares a checked copy under
`$FORMALYS_HOME/recovered/` while your service is stopped.

## Update

Stop the service before applying a staged update or rolling back.

```bash
./formalys-home update-fetch --file /private/updates/RELEASE.tar.gz
./formalys-home stop
./formalys-home update-apply VERSION
./formalys-home start
./formalys-home status
```

An operator with shell access can also install a trusted local kit without a
signature, run `versions` from that kit to stage it, then select it with
`update-apply`. Browser updates and rollbacks require a signed release.
After ownership is transferred, run `./formalys-home update-operator grant`
on the host to grant browser update access to the new owner.

## Historical developer checks

The following smoke scripts require a debug build of the old web server.
They are retired from release-kit acceptance.

- `scripts/catalog-smoke.py`
- `scripts/csv-import-smoke.py`
- `scripts/designer-evolve-smoke.py`
- `scripts/field-ids-smoke.py`
- `scripts/history-smoke.py`
- `scripts/impact-smoke.py`
- `scripts/impact-summary-smoke.py`
- `scripts/label-inherit-smoke.py`
- `scripts/label-overrides-smoke.py`
- `scripts/members-smoke.py`
- `scripts/my-access-smoke.py`
- `scripts/my-sessions-smoke.py`
- `scripts/portable-cores-smoke.py`
- `scripts/provenance-smoke.py`
- `scripts/public-origin-smoke.py`
- `scripts/records-smoke.py`
- `scripts/report-smoke.py`
- `scripts/shared-cores-smoke.py`
- `scripts/sso-links-smoke.py`
- `scripts/sso-preflight-smoke.py`
- `scripts/views-smoke.py`
- `scripts/web-smoke.py`
