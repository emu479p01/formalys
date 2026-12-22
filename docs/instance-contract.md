# Fresh instance contract for 1.0.0

Implementation target for the new installer and web client. The 0.32 launcher
does not implement this contract. No 0.32 database can be opened by the new
installer, even in read/write test mode.

Identity follows `.doxbev/identity-v2.md`: accounts are email and password.
SSO is optional, linked per person later, and off until the Master Admin
enables a tested provider. Password sign-in stays available while SSO is on.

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
formalys-web instance serve --state-dir D --listen ADDR --tls-cert F --tls-key F
formalys-web instance setup-code --state-dir D
formalys-web instance recover-owner --state-dir D --owner-email E [--password-file F | --setup-code]
```

`recover-owner` needs the service stopped. It ends every session, clears login
locks and pending sign-ins, and unlinks the SSO identities of the old and new
owner. While owner setup is pending it accepts `--setup-code` only.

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
| POST /api/setup/complete | pending setup code, email and password. Consume the code and create the owner atomically. Sign in next |
| POST /api/login | email and password. Always available in 1.0.0. Rotate the session cookie and return ok |
| POST /api/auth/access/session | empty JSON object. Access must be enabled. Linked issuer+subject signs in. An unlinked verified identity is told to sign in with a password and link, without revealing whether an account exists |
| GET /api/auth/oidc/start | OIDC must be enabled. Redirect using state, nonce and PKCE |
| GET /api/auth/oidc/callback | exchange a valid code once, verify claims, issue a session only for a linked identity, return to the fixed home route |
| GET /api/me | id, email, displayName, locale, roles, isMasterAdmin and capabilities. `capabilities.changePassword` is true because password sign-in stays available |
| POST /api/account/change-password | signed-in person. Verify `currentPassword`, store `newPassword`, end every session for that account, issue a new password session, audit the change |
| POST /api/logout | revoke the server session and expire its cookie |
| GET /api/metadata | app list and runtime metadata filtered by Open and effective object privileges |
| GET /api/system/sign-in-policy | Master Admin. Current Access and OIDC settings. Secrets are never returned |
| PUT /api/system/sign-in-policy | Master Admin, fresh password sign-in. Save provider settings. Enabling requires a successful test. Switching off ends SSO sessions |
| POST /api/system/sign-in-policy/test | Master Admin, fresh password sign-in. `{provider:"access"\|"oidc"}` |
| GET /api/account/identities | signed-in person's linked identities |
| POST /api/account/identities/link | confirm password, then complete Access or OIDC to link |
| DELETE /api/account/identities/:id | unlink own identity |
| POST /api/system/security/users/:id/allow-sso-link | Master Admin. One-time permission with expected SSO email, 7 days |
| DELETE /api/system/security/users/:id/identities/:identityId | Master Admin unlinks one identity |

Password sessions do not depend on the Cloudflare assertion. An Access session
needs a valid assertion for the same issuer and subject on every request; a
missing or different one ends the session and clears the cookie. If the
provider's keys cannot be fetched, the request is answered 503 with
`Retry-After`; the session and cookie stay and nobody is signed in by it.
When Access is off, the assertion header is ignored. The OIDC client secret lives in
`<state_dir>/oidc-secret` (mode 0600), never in the database or API responses.
Backups must exclude that file.

Password lockout is keyed by the pair of email and connecting address. A
source has its own progressive delay. Failures on one address never refuse a
correct password from an address that has not failed. Behind a reverse proxy
or Cloudflare Tunnel the connecting address is the proxy, so every client
shares one source; that is a documented limit, and forwarded headers are not
trusted.

Password hashing is bounded. A locked or delayed source is refused without
hashing. One source (an IPv4 address or an IPv6 /64) may have 4 hashes running
or queued, part of the queue is kept for sources with none, and signed-in
people have their own slot for changing a password or confirming a link.
Behind a proxy that hides the source, all sign-ins count as one: a flood can
then answer `busy` to other sign-ins, setup and invite acceptance, and repeated
failures delay them. Sessions already signed in, password change and link
confirmation still work. Limit the request rate at the proxy. Many sources
attacking together can also fill the queue.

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
