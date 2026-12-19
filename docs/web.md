# Formalys web guide (synthetic local sandbox)

This guide covers the local browser UI and HTTPS API in
[`docs/web-contract.md`](web-contract.md). Use it only with synthetic data and
trusted local files. `DEV`, `UAT` and `PROD` are local simulation labels, not
production deployment targets.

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
chmod 600 "$sandbox/alice-designer.key"
```

`issue` prints exactly one 64-character lowercase hex key to stdout. Give a
user one app and either the `designer` or `viewer` role. In `DEV`, issuing a
designer key for a new app also provisions its starter form. Keep keys in
private local files; never put them in frontend storage or source control.

Rotate a key by running `issue` again for the same user, role and app. The new
key replaces the old one and invalidates all existing sessions for that user's
key. Issue and rotate offline with the operator workflow; there is no web key
management endpoint.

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
2. **View or edit.** A `viewer`, and any designer on a read-only form, sees the
   form without save controls. Only a `DEV` designer can save changes. Add,
   edit, remove and reorder fields, check the live preview, then choose **Save revision**.
3. **Save.** Saving sends the current revision with the exact form shape. The
   server validates a trimmed nonempty title, 1–32 fields with unique labels up
   to 80 Unicode characters and no control characters, allowed kinds
   (`text`, `number`, `date`, `checkbox`), and a total body limit of 32 KiB.
4. **Resolve conflicts explicitly.** If the server returns `409` because the
   revision is stale, the page keeps the draft and reports the conflict. Reload
   the latest form, review or re-apply your changes, preview, and save again.
   It must not silently overwrite newer changes.
5. **Sign out.** Logout clears the session cookie and returns to the signed-out
   state. A rotated key also ends existing sessions.

Successful saves update the form revision. The authenticated audit endpoint
returns the latest 50 app events, newest first. API replies are JSON; POST
requests require an exact `Origin`, `application/json`, and the session cookie
(login excepted), and the public page uses only local CSS and JavaScript
resources.

## Automated option

For an automated synthetic check that exercises the same contract without
manual browser steps, run the executable smoke script from the repository root:

```bash
python3 scripts/web-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
```

It is the executable automated option alongside the manual HTTPS workflow above.

## Exclusions

- Synthetic fixtures and fake identities only; do not use real customer data,
  real credentials or confidential records.
- Loopback-only local sandbox: do not expose it through tunnels, public DNS,
  public interfaces or real certificates, and do not represent `DEV`/`UAT`/
  `PROD` as actual environments.
- No production identity provider, multi-tenant authorization, key recovery
  service or remote administration API.
- Browser writes are limited to a `DEV` designer; `UAT` and `PROD` forms are
  read-only simulations.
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
