# Formalys web guide (synthetic local sandbox)

This guide covers the local browser UI and HTTPS API in
[`docs/web-contract.md`](web-contract.md), plus saved-form records and app
administration in [`docs/records.md`](records.md). Use it only with synthetic
data and trusted local files. `DEV`, `UAT` and `PROD` are local simulation
labels, not production deployment targets. There is no public infrastructure,
hosted service or external deployment target.

## Prerequisites and trusted local HTTPS

`formalys-web` binds IPv4 `127.0.0.1` on the explicit nondefault unprivileged
port in `ORIGIN`. Use a lowercase `.test` hostname that resolves to `127.0.0.1`
on this machine (for example through `/etc/hosts` or a local resolver), with a
separate host per environment:

| `ENV` | Example `ORIGIN` |
|---|---|
| `DEV` | `https://demo.test:8443` |
| `UAT` | `https://uat.demo.test:8444` |
| `PROD` | `https://prod.demo.test:8445` |

Create a certificate for the exact hostname with a local CA such as `mkcert`,
and make sure the browser trusts that CA:

```bash
sandbox=$(mktemp -d)
mkdir -p "$sandbox/tls"
mkcert -install
mkcert -cert-file "$sandbox/tls/demo.test-cert.pem" \
  -key-file "$sandbox/tls/demo.test-key.pem" demo.test
```

For another environment, issue a certificate for that environment's hostname
and use that same hostname in `ORIGIN`. Do not reuse a hostname across `ENV`
values. Keep the certificate key and database private; do not commit them.

Use certificate verification normally. Do not use insecure verification flags
or workarounds such as `curl -k`/`--insecure`, browser certificate-ignore
switches, or `NODE_TLS_REJECT_UNAUTHORIZED=0`.

## Upgrade from a stopped 0.2.0 web database

Before opening an existing 0.2 web database with the 0.3.0 server, stop all
older servers and make an offline backup in a private local directory with
restrictive permissions. Back up the database file and its SQLite journal, if
present; keep the backup private and out of source control.

```bash
cp "$db" "$sandbox/backup-demo-web.db"
chmod 600 "$sandbox/backup-demo-web.db"
```

After verifying the origin, instance and `ENV`, opening the 0.2 database
upgrades it transactionally. Never run older versions on upgraded files. The
simulated CLI database stays separate and is not upgraded by the web binary.

## Initialize, issue scoped keys offline, and serve

Build the workspace, then run the local CLI from the repository root. Key issue
is an offline operator command, scoped to one instance/environment/origin,
user, role and app:

```bash
cargo build --locked
formalys_web() {
  "${CARGO_TARGET_DIR:-target}/debug/formalys-web" "$@"
}
db="$sandbox/demo-web.db"
origin="https://demo.test:8443"

formalys_web init "$db" demo DEV "$origin"
formalys_web issue "$db" demo DEV "$origin" alice designer inventory \
  > "$sandbox/alice-designer.key"
formalys_web issue "$db" demo DEV "$origin" bob viewer inventory \
  > "$sandbox/bob-viewer.key"
formalys_web issue "$db" demo DEV "$origin" carol app-admin inventory \
  > "$sandbox/carol-admin.key"
chmod 600 "$sandbox/alice-designer.key" "$sandbox/bob-viewer.key" \
  "$sandbox/carol-admin.key"
```

`issue` prints exactly one 64-character lowercase hex key to stdout. Give a
user one app and the `designer`, `viewer` or `app-admin` role. In `DEV`,
issuing a designer key for a new app also provisions its starter form. Issue
`app-admin` only for an existing app: in `DEV`, an app administrator may
manage data editing only for existing viewers of that app, and the role
conveys no record or design writes. Keep keys in private local files; never
put them in frontend storage or source control.

Rotate a key by running `issue` again for the same user, role and app. The new
key replaces the old one, invalidates all existing sessions for that user's
key and resets that user's supplemental privileges. Issue and rotate offline
with the operator workflow; there is no web key management endpoint.

Start the HTTPS listener against an existing database:

```bash
formalys_web serve "$db" demo DEV "$origin" \
  "$sandbox/tls/demo.test-cert.pem" "$sandbox/tls/demo.test-key.pem"
```

Open the `ORIGIN` in the browser. `DEV`, `UAT` and `PROD` databases use their
matching environment and hostname.

## Browser workflow

1. **Sign in.** Enter the issued key on the public page. Login sets a secure
   session cookie in the browser; the page never stores keys or sessions in
   JavaScript storage. The page displays `ENV` and `ORIGIN`.
2. **Use the tabs.** The authenticated workspace has three tabs: **Designer**,
   **Records** and **App Admin**. All roles can read their app's form and
   records. **App Admin** is for app administrators managing viewer data
   editing in `DEV`.
3. **Designer tab.** A `viewer`, an `app-admin` and any designer on a
   read-only form see the form without save controls. Only a `DEV` designer
   can save changes. Add, edit, remove and reorder fields, check the live
   preview, then choose **Save revision**.
4. **Save the form.** Saving sends the current revision with the exact form
   shape. The server validates a trimmed nonempty title, 1–32 fields with
   unique labels up to 80 Unicode characters and no control characters,
   allowed kinds (`text`, `number`, `date`, `checkbox`), and a total body
   limit of 32 KiB.
5. **Records tab.** Read saved-form records for the current form, with
   one-based pages of 20 rows, newest ID first, and optional literal substring
   search up to 100 characters. Only a `DEV` designer or a `DEV` viewer granted
   editor access can create, update or delete records; `UAT` and `PROD` are
   read-only, and an app administrator has no record writes. Values align with
   the saved field order, with typed values and `null` for optional blanks.
   Deletes are permanent, row versions increase on update, and stale form or
   row writes return `409`. Activity logs show mutation outcomes without
   submitted field values. See [`records.md`](records.md) for exact validation
   and API shapes.
6. **Schema lock.** Field definitions are locked while the app has records,
   but title edits remain allowed. Conflicting structural changes return
   `409`.
7. **App Admin tab.** In `DEV`, an app administrator can list existing viewers
   of the same app and grant or revoke their data-editing access. The role
   only manages data editing: it cannot grant itself access, target designers,
   administrators or foreign apps, or write records or designs. Authorization
   is rechecked on each operation, including active sessions. Reissuing any
   key resets supplemental privileges and sessions.
8. **Resolve conflicts explicitly.** If the server returns `409` because the
   revision is stale, the page keeps the draft and reports the conflict. Reload
   the latest form, review or re-apply your changes, preview, and save again.
   It must not silently overwrite newer changes.
9. **Sign out.** Logout clears the session cookie and returns to the signed-out
   state. A rotated key also ends existing sessions.

Successful saves update the form revision. Record endpoints inherit cookie
authentication, app scope derived from the session, exact POST `Origin`, JSON,
the 32 KiB request limit and the optional `X-Formalys-Scope` precondition;
responses include `can_write` and `is_admin` where documented. The
authenticated audit endpoint returns the latest 50 app events, newest first.
API replies are JSON; POST requests require an exact `Origin`,
`application/json`, and the session cookie (login excepted), and the public
page uses only local CSS and JavaScript resources.

## Automated option

For automated synthetic checks that exercise the same contract without manual
browser steps, run the smoke scripts from the repository root:

```bash
python3 scripts/web-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
./scripts/records-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
```

`scripts/records-smoke.py` is executable and covers saved-form record CRUD,
schema locking, app-admin viewer permissions and `DEV` write scope. They are
the executable automated options alongside the manual HTTPS workflow above.

## Exclusions

- Synthetic fixtures, fake identities and synthetic records only; do not use
  real customer data, real credentials, sensitive figures or confidential
  records. Keep offline database backups private.
- Loopback-only local sandbox with no public infrastructure: do not expose it
  through tunnels, public DNS, public interfaces or real certificates, and do
  not represent `DEV`/`UAT`/`PROD` as actual environments.
- No production identity provider, multi-tenant authorization, key recovery
  service or remote administration API.
- Browser writes are limited to a `DEV` designer, plus record writes by a
  `DEV` designer or a `DEV` viewer granted editor access; an app administrator
  may only manage data editing for existing viewers in `DEV`. `UAT` and `PROD`
  forms and records are read-only simulations. Field definitions stay locked
  while records exist, except for title edits.
- Never run older versions against an upgraded database; stop servers and keep
  a private offline backup first.
- No third-party web resources, inline scripts or inline styles in the public
  page, and no keys or sessions in JavaScript storage.
- No TLS verification bypasses or insecure client flags. Stop and fix local CA
  or hostname trust instead.

## Draft recovery

If the session expires or a different account signs into another tab, the studio holds an unsaved draft in memory. Sign back in as the same designer on the same app in that tab. A newer server revision triggers the comparison view. Reloading the page, closing the tab or signing into another account discards the draft. Preview entries are temporary and never saved.

For an optional DOM test with mock API responses, install jsdom in a disposable directory using Node.js 26 and npm. This test runs separately from the real TLS checks.

```bash
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts jsdom@31.3.0
NODE_PATH="$deps/node_modules" node scripts/designer-test.cjs
```
