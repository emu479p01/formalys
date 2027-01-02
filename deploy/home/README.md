# Install Formalys Home

Use the Home kit on a Linux x86-64 machine with Python 3, OpenSSL, curl and
`flock` from util-linux. Unpack the kit and check it before you run anything:

```bash
sha256sum -c formalys-home-VERSION-linux-x86_64.tar.gz.sha256
tar -xzf formalys-home-VERSION-linux-x86_64.tar.gz
cd formalys-home-VERSION-linux-x86_64
```

Compare the kit's SHA-256 with the value in the release's signed
`manifest.json`. Verify that manifest with its `manifest.sig` and the public key
you obtained through a trusted channel. The command prints
`Signature Verified Successfully` when the check passes:

```bash
openssl pkeyutl -verify -rawin -pubin -inkey PUBLIC_KEY.pem -in manifest.json -sigfile manifest.sig
```

## Contents

- [Start your instance](#start-your-instance)
- [Back up and restore](#back-up-and-restore)
- [Update](#update)

## Start your instance

Choose one folder for your instance's data and make it the `FORMALYS_HOME` in
every terminal. Add it to `~/.bashrc` so new terminals find your instance, and
run the export once in your current terminal:

```bash
echo 'export FORMALYS_HOME="$HOME/.local/share/formalys-records"' >> ~/.bashrc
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

`init` asks for:

- **Instance name**: starts with a lowercase letter, then lowercase letters,
  digits, `_` or `-`, up to 48 characters.
- **Environment**: `DEV`, `UAT` or `PROD`. Choose `PROD` for real business data.
- **HTTPS origin**: for a local install use a hostname and a port above 1023,
  such as `https://formalys.test:18443`. An origin without a port needs
  `FORMALYS_LISTEN` (or `--listen`) set to a local address and port this user
  can bind, so Formalys knows where to listen.
- **Owner email**: the address of the first owner, who signs in with it.
- **Master Admin setup**: type `password` and enter a password of at least 12
  characters twice, or type `code` to get a one-time setup code that `init`
  prints. You claim the owner account in the browser with that code.

On the browser computer, the origin hostname must resolve to this machine. For
a local install, add `127.0.0.1 formalys.test` to `/etc/hosts` (run the edit
with `sudo`). Then trust the public CA certificate in your browser's
certificate authorities settings. Copy `$FORMALYS_HOME/tls/ca.crt` to the
browser computer through a trusted channel. Open the configured HTTPS URL and
sign in with your owner password, or claim the owner account with the setup
code. SSO is optional and can be configured by the owner after installation.

Check status with `./formalys-home status`. Server and update logs live in
`$FORMALYS_HOME/log/`.

Set `FORMALYS_TRUSTED_PROXY` and `FORMALYS_CLIENT_ADDRESS_HEADER` in the
environment of `start` only when a reverse proxy or tunnel connects to
Formalys. The first is the address or range the proxy connects from, such as
`127.0.0.1/32`. The second is `cf-connecting-ip` or `x-forwarded-for`. Set both
or neither. A wrong value lets visitors fake the address they appear to come
from.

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

For browser backups, same-instance restore and what a backup holds, see [Backups and restore](../../docs/backups.md).

Stop the service before making or verifying a backup. `backup` prints a line
`backup: PATH`. `BACKUP_NAME` is the last part of that path.

A backup set holds the database, configuration, attachments (`files/`),
archived documents (`archive/`) and installed fonts (`fonts/`). It never holds a
key, and not the Google Fonts API key: enter that again on a new instance. Its `manifest.json`
names the keys it needs: `key_id` for the instance encryption key and
`field_key_id` for the key that decrypts encrypted fields (`null` when the
instance has none). `key-export --file F` writes the first key to `F` and, when
the instance has a field key, the second to `F.fields`. Keep both: without them
a restore is refused.

```bash
./formalys-home stop
./formalys-home backup
./formalys-home verify-backup BACKUP_NAME
./formalys-home key-export --file /private/transfer/formalys.key
./formalys-home start
```

Pack the verified backup with `tar`, not `cp`. Copying can change the private
permissions (`0700` folders and `0600` files), and `restore` refuses a backup
with other modes:

```bash
mkdir -p /private/transfer
tar -cpf /private/transfer/formalys-backup.tar -C "$FORMALYS_HOME/backups" BACKUP_NAME
```

Move the archive and the exported key files to the destination separately, and
keep them all private: `formalys.key` and, when `key-export` wrote it,
`formalys.key.fields` in the same folder. Provider client secrets and the old TLS certificate and key stay on the source
server.

On the destination, unpack a verified compatible kit and choose a new,
empty state directory. Unpack the backup with `tar -xpf`, which keeps the
permissions. Make the transferred key files readable only by you (`chmod 600`,
or `chmod 400`):

```bash
mkdir -p /private/backups
tar -xpf /private/transfer/formalys-backup.tar -C /private/backups
export FORMALYS_HOME="$HOME/.local/share/formalys-records"
chmod 600 /private/transfer/formalys.key*
./formalys-home key-import /private/transfer/formalys.key
```

`key-import` takes `formalys.key.fields` when it is beside `formalys.key`, and
prints the key IDs. Compare them with `key_id` and `field_key_id` in
`/private/backups/BACKUP_NAME/manifest.json`. Only IDs are printed, never a
key. If an ID differs or a key is missing, run `key-import` again with the right
files; it replaces both imported keys. Before it creates anything, `restore`
refuses a wrong or missing key and keeps the imported keys until you replace
them or restore succeeds.

```bash
./formalys-home restore /private/backups/BACKUP_NAME
./formalys-home start
./formalys-home status
```

For cutover, stop the source before serving users from the destination.
Route the hostname to the destination and trust its new public CA. Sign in
with the owner password. All restored sessions have ended and SSO is off.
The `recover BACKUP_NAME` command instead prepares a checked copy under
`$FORMALYS_HOME/recovered/` while your service is stopped.

### Backups made by 1.2 or earlier

These sets are format 1. `verify-backup`, `recover` and `restore` still read
them, but they do not include `archive/` or `fonts/`. When the database in such
a set lists archived documents or installed fonts, the commands warn that they
are not in the backup: make a new backup on the source instance. A set whose database records a
field key also needs that key to restore. Run `key-export` of this version on
the source instance. If the source is gone and you kept a copy of its
`field-encryption.key`, put the copy beside the exported key as
`formalys.key.fields`.

## Update

Stop the service before applying a staged update or rolling back.

```bash
./formalys-home update-fetch --file /private/updates/RELEASE.tar.gz
./formalys-home stop
./formalys-home update-apply VERSION
./formalys-home start
./formalys-home status
```

`./formalys-home update-delete VERSION` deletes a staged version that is no
longer needed. The service can keep running.

An operator with shell access can also install a trusted local kit without a
signature, run `versions` from that kit to stage it, then select it with
`update-apply`. Browser updates and rollbacks require a signed release.
To allow browser updates, run `./formalys-home update-operator grant` once on
the host. Run it again after ownership is transferred.
