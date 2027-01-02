# Fresh instance contract for 1.0.0

[Documentation index](README.md)

Implementation target for the new installer and web client. The 0.32 launcher
does not implement this contract. No 0.32 database can be opened by the new
installer, even in read/write test mode.

Identity follows `.doxbev/identity-v2.md`: accounts are email and password.
SSO is optional, linked per person later, and off until the Master Admin
enables a tested provider. Password sign-in stays available while SSO is on.

## Contents

- [Installation boundary](#installation-boundary)
- [Browser handoff](#browser-handoff)
- [Behind a proxy](#behind-a-proxy)
- [Home and navigation](#home-and-navigation)

## Installation boundary

Home and Compose use the same instance, environment, HTTPS origin and owner
email. Installation never asks for or accepts SSO settings. Refuse a nonempty
unrecognized state directory before creating files. Refuse a legacy database,
current.json or alice-designer.key. The installer owns a private directory,
holds the instance lock, and publishes the ready marker only after schema,
identity, credential or pending setup, and key files are durable. A failed
setup must never cause automatic reinitialization.

```
formalys-web instance init --state-dir D --instance N --env DEV|UAT|PROD --origin URL --owner-email E --password-file F
formalys-web instance init --state-dir D --instance N --env DEV|UAT|PROD --origin URL --owner-email E --setup-code
formalys-web instance check --state-dir D
formalys-web instance serve --state-dir D --listen ADDR --tls-cert F --tls-key F [--trusted-proxy ADDR_OR_CIDR]... --client-address-header NAME
formalys-web instance setup-code --state-dir D
formalys-web instance recover-owner --state-dir D --owner-email E [--password-file F | --setup-code]
formalys-web instance backup-create --state-dir D
formalys-web instance backup-verify --state-dir D --name N
formalys-web instance backup-prepare --state-dir D --name N --out DIR --account ID
formalys-web instance restore-protocol
```

`recover-owner` needs the service stopped. It ends every session, clears login
locks and pending sign-ins, and unlinks the SSO identities of the old and new
owner. While owner setup is pending it accepts `--setup-code` only.

`backup-create`, `backup-verify`, `backup-prepare` and `restore-protocol` are
offline commands used by the update runner. Like `instance check`, they take no
lock because the caller holds it. Their last stdout line is one JSON object
(`{"name":...}` or `{"v":1}` on exit 0; `{"error":code}` on exit 1).
`backup-prepare` verifies the set, copies and sanitizes `web.db` (clears
sessions, OIDC logins, link intents and setup hash, switches SSO off, runs
`VACUUM` and appends a `backup_restore` audit row), copies `files/`, `archive/`
and `fonts/` into `DIR`, and fsyncs.

`--mode`, `--access-issuer`, `--access-aud`, `--oidc-issuer`, `--oidc-client-id`
and `--oidc-secret-file` are removed. `instance check` exits 0 only for valid
1.0 state and prints `owner: present` or `owner: pending` plus
`setup-code: pending` when a setup code is outstanding.

Use schema::initialize with an exclusive new database path. In its transaction,
install the account and metadata tables, provision exactly one enabled local
owner or a single pending setup, and record an installation audit event. No
business apps, metadata examples, demo users, generated login keys or records.
SSO never creates an account or claims ownership. Two concurrent setup
completions with one code still produce one owner.

## Browser handoff

The browser sends credentials only over HTTPS to its own configured origin.
Use JSON, camelCase and a no-store response for every identity endpoint. Never
put a token, password, setup code, secret or raw identity assertion in a log.
An error response has a stable code and a user-safe error string.

| Request | Success contract |
|---|---|
| GET /api/context | instance, env and origin only |
| GET /api/health | readiness only |
| GET /api/setup/status | required, branding.title, signIn {password:true, access:bool, oidc:bool}. `access` is true only when Access is enabled and a valid assertion is present |
| POST /api/setup/complete | pending setup code, email and password. Consume the code and create the owner atomically. Sign in next. 403 `invalid_code` for a wrong code or email, 429 `setup_blocked` for an address with too many wrong attempts, 410 `setup_expired` after 15 minutes |
| POST /api/login | email and password. Always available in 1.0.0. Rotate the session cookie and return ok |
| POST /api/auth/access/session | empty JSON object. Access must be enabled. Linked issuer+subject signs in. An unlinked verified identity is told to sign in with a password and link, without revealing whether an account exists |
| GET /api/auth/oidc/start | OIDC must be enabled. Redirect using state, nonce and PKCE |
| GET /api/auth/oidc/callback | exchange a valid code once, verify claims, issue a session only for a linked identity, return to the fixed home route |
| GET /api/me | id, email, displayName, locale, roles, isMasterAdmin, isPrimaryOwner and capabilities. `capabilities.changePassword` is true because password sign-in stays available |
| POST /api/account/change-password | signed-in person. Verify `currentPassword`, store `newPassword`, end every session for that account, issue a new password session, audit the change |
| POST /api/logout | revoke the server session and expire its cookie |
| GET /api/metadata | app list and runtime metadata filtered by Open and effective object privileges, with labels in the language of the account |
| GET /api/system/sign-in-policy | Master Admin. Current Access and OIDC settings. Secrets are never returned |
| PUT /api/system/sign-in-policy | Master Admin, fresh password sign-in. Save provider settings. Enabling requires a successful test. Switching off ends SSO sessions |
| POST /api/system/sign-in-policy/test | Master Admin, fresh password sign-in. `{provider:"access"\|"oidc"}` |
| GET /api/account/identities | signed-in person's linked identities |
| POST /api/account/identities/link | confirm password, then complete Access or OIDC in the same session to link |
| PUT /api/system/master-admins/:id | Primary owner, fresh password sign-in. `{confirmation:"<email>"}`. Makes the account a Master Admin and ends its sessions. 409 `not_eligible` for a disabled account or an existing Master Admin |
| DELETE /api/system/master-admins/:id | Primary owner, fresh password sign-in. Removes the right and ends its sessions and tokens. 409 `primary_owner` for the primary owner |
| DELETE /api/invites/:id | Master Admin. Cancels an invite. 409 `invite_accepted` after it was accepted |
| GET /api/system/apps/:app/removal | Master Admin. What removing the application deletes, what blocks it, and the `revision` it was read at |
| DELETE /api/system/apps/:app | Master Admin, fresh password sign-in. `{confirmation:"<app>", backup:"<set>", revision}`. `revision` is optional. 409 `stale_revision` when the workspace changed since that revision, `backup_required` unless the set is verified and at most 15 minutes old, `blocked` with the reasons, or `busy` |
| GET /api/system/apps-models | Master Admin. Each application and its models with `version`, or null. The version of an application is that of its lowest layer |
| POST /api/designer/packages/import/preview | Also returns `package.versions`: `{model, layer, installed, incoming, older}` for each model in the package |
| POST /api/designer/change-sets/apply | `confirmOlderVersion:true` is needed for a package that is older than the installed version, otherwise 409 `older_version_unconfirmed` |
| DELETE /api/account/identities/:id | unlink own identity |
| POST /api/system/security/users/:id/allow-sso-link | Master Admin. One-time permission with expected SSO email, 7 days |
| DELETE /api/system/security/users/:id/identities/:identityId | Master Admin unlinks one identity |
| POST /api/system/security/users/:id/reset-password | Master Admin, fresh password sign-in. `{newPassword}`. Ends that account's sessions. 409 `owner_password` for the Master Admin's own account, which uses change-password |
| POST /api/system/view-tokens | Master Admin, fresh password sign-in. Creates a view token and shows it once. Listing and revoking need no fresh sign-in |
| POST /api/system/function-tokens | Master Admin, fresh password sign-in. `{name, functions, runAs, expiresAt?}`. Creates a function token and shows it once. `runAs` is the own account or an enabled one that is not a Master Admin. Listing and revoking need no fresh sign-in |
| GET, POST /api/action/:name | Signed in, with the right to run the function. GET returns what it takes, POST runs it. 422 when an argument is refused |
| GET /api/v1/functions, GET, POST /api/v1/functions/:name | Function token only; cookies are ignored. 401 for a bad token, 404 for a function it may not run, 429 with `Retry-After` over the limits |
| GET /api/system/info | Master Admin, `no-store`. Server version, `backupSchemaVersion`, `startedAt`, `uptimeSeconds`, `deployment`, `os`, `arch`, `cpus`, `memory`, `sqliteVersion` and `timezone` |
| GET /api/system/database/diagnostics | Master Admin, `no-store`. Read-only `quick_check` and foreign key check table by table, journal mode, sizes and 20 largest tables. No statement runs longer than 1.5 s; a table that needs longer is listed in `notChecked` (its `rows` may be null). Runs one at a time off async threads, 409 `busy` if already running, if the database is locked, or past 60 s |
| GET /api/system/backups | Master Admin, `no-store`. Backup list (newest first, with `readable`, format, key and instance flags, `lastVerified`), active `job`, `filesystem`, `estimateBytes`, and `restore` availability |
| POST /api/system/backups | Master Admin, `{}` → 202 `{job}`. Starts an online format 2 backup. 409 `busy` (also for verify and delete when a configured runner cannot be asked whether it is restoring), 507 `no_space` |
| POST /api/system/backups/{name}/verify | Master Admin, `{}` → 202 `{job}`. Verifies filenames, permissions, hashes, integrity, identity and keys |
| GET /api/system/backups/{name}/preview | Master Admin. Backup vs current counts and restore warnings (`field_key_mismatch` and `owner_setup_pending` block restore); 409 `wrong_instance` or `key_mismatch` for a foreign set |
| DELETE /api/system/backups/{name} | Master Admin, fresh password sign-in. 204. Refused (409 `busy`) while a backup job or restore runs |
| POST /api/system/backups/{name}/download-ticket | Master Admin, fresh password sign-in, `{}`. Returns `{url, expiresAt}`, single use, 60 s, bound to account and session |
| GET /api/system/backups/{name}/download?ticket= | Master Admin. Streams `NAME.tar` with permissions kept (`Content-Disposition: attachment`). 403 `ticket_invalid` on bad or expired ticket |
| POST /api/system/backups/{name}/restore | Primary owner, fresh password sign-in, `x-formalys-update-id`, `{confirm:"<instance>"}`. 202 with the runner restore job (followed via `GET /api/updates?id=ID`); 409 `owner_setup_pending` for a set taken before the owner setup was finished |
| POST /api/updates/delete | Primary owner, `x-formalys-update-id`, `{version, if_current, confirm:true}`. 202 with the job (followed via `GET /api/updates?id=ID`). 409 `runner_old` when the image or kit is older than 1.13.0. The job fails with `in_use` for a version that is still needed. `GET /api/updates` marks each staged version with `removable` |

Password sessions do not depend on the Cloudflare assertion. An Access session
needs a valid assertion for the same issuer and subject on every request; a
missing or different one ends the session and clears the cookie. If the
provider's keys cannot be fetched, the request is answered 503 with
`Retry-After`; the session and cookie stay and nobody is signed in by it.
When Access is off, the assertion header is ignored. The OIDC client secret lives in
`<state_dir>/oidc-secret` (mode 0600), never in the database or API responses.
Backups must exclude that file.

Password lockout is keyed by the pair of email and client address. A source
has its own progressive delay. Failures on one address never refuse a correct
password from an address that has not failed. The client address is the TCP
peer, unless a trusted proxy is configured (see "Behind a proxy"). IPv4-mapped
IPv6 addresses count as IPv4, and an IPv6 address counts by its /64, in every
limit, including the database lock keys.

Password checks take turns. For one email and client address, one sign-in is
checked at a time, so requests sent together cannot pass the lock. Confirming
the current password (change password, link an identity) takes turns the same
way for one account and session. Up to 16 requests may hold or wait for one
turn; more are answered `busy`. Other emails, addresses and sessions do not
wait.

Wrong setup codes are counted per client address. After 10, that address is
refused for 15 minutes with `setup_blocked`; other addresses may still finish
setup. A new setup code starts every address again.

Password hashing is bounded. A locked or delayed source is refused without
hashing. One source (an IPv4 address or an IPv6 /64) may have 16 hashes running
or queued, part of the queue is kept for sources with none, and signed-in
people have their own slot for changing a password or confirming a link.
Waiting in the queue is normal; `busy` means the queue is full. An office behind
one address can therefore sign in together. Many sources attacking together can
still fill the queue; limit the request rate at the proxy.

## Behind a proxy

Without a trusted proxy, every request behind Cloudflare Tunnel or a reverse
proxy has the proxy's address, so all people share one source: one stranger's
wrong passwords delay everybody. Configure the proxy as trusted:

```
--trusted-proxy ADDR_OR_CIDR     (repeat for each proxy; 127.0.0.1 or ::1 or a CIDR)
--client-address-header NAME     cf-connecting-ip or x-forwarded-for
```

The two options must be given together. A range that covers every address
(`0.0.0.0/0` or `::/0`) is refused at start. The header is read only when the
TCP peer is inside a trusted range; from any other peer it is ignored.

- `cf-connecting-ip`: exactly one header with one valid address is used.
  Missing, repeated or invalid, the TCP peer is used.
- `x-forwarded-for`: all header lines are joined in order and read from the
  right; the first address that is not a trusted proxy is the client. Entries
  left of it are not read. An invalid entry before a client is found, or only
  trusted entries, means the TCP peer is used.

Cloudflare Tunnel, plain steps:

1. Run `cloudflared` on the same host as Formalys, and point the tunnel at the
   loopback listen address of Formalys (for example `https://127.0.0.1:8443`).
   Formalys serves its own certificate, so give cloudflared the name on that
   certificate (`originServerName`) and keep certificate verification on.
2. Start Formalys with the loopback proxy addresses and the Cloudflare header:
   `instance serve ... --listen 127.0.0.1:8443 --trusted-proxy 127.0.0.1 --trusted-proxy ::1 --client-address-header cf-connecting-ip`
3. Keep the listen address on loopback or a private interface. Do not open the
   port to the internet directly.

nginx, plain steps:

1. Terminate TLS in nginx and proxy to Formalys on loopback.
2. In the location block, set the header to the real peer, replacing any value
   the client sent: `proxy_set_header X-Forwarded-For $remote_addr;`
3. Start Formalys with `--trusted-proxy 127.0.0.1 --client-address-header x-forwarded-for`.
   If nginx is on another host, name that host's address instead of 127.0.0.1.

Check after setup: a wrong password from one browser must not block a correct
sign-in from another browser on another network.

Treat a 401 as unauthenticated, 403 as forbidden and 409 as a state conflict.
An expired or rejected login cannot display the previous user's workspace.

## Home and navigation

The owner sees an empty home with Create application and Import package on a
fresh DEV instance. In UAT and PROD show Import package only. An app without
menus is still visible to its owner in the management list. The designer
catalog uses Customize independently from runtime Open. A user with no grants
gets an access explanation. A failed request offers retry and never simulates
an empty installation.

Page URLs use /app/{app}/form/{form} and /designer/app/{app}/model/{model}.
API URLs retain the Emu route names. Resolve ownership from persisted objects
and validate every referenced app. Reject ambiguous lookups. Opening or editing
another app never changes an account-wide active app. Partition unsaved state
by account, app and object. Protect dirty drafts on navigation, then
clear all private state on identity changes. Recheck grants on every operation.
