# Fresh instance contract for 1.0.0

Implementation target for the new installer and web client. The 0.32 launcher
does not implement this contract. No 0.32 database can be opened by the new
installer, even in read/write test mode.

## Installation boundary

Home and Compose use the same instance, environment, HTTPS origin, owner email
and sign-in mode. Refuse a nonempty unrecognized state directory before creating
files. Refuse a legacy database, current.json or alice-designer.key. The
installer owns a private directory, holds the instance lock, and publishes the
ready marker only after schema, identity, credential or pending claim, and key
files are durable. A failed setup must never cause automatic reinitialization.

Use schema::initialize with an exclusive new database path. In its transaction,
install the account and metadata tables, provision exactly one enabled local
owner or a single pending claim and record an installation audit event. No
business apps, metadata examples, demo users, generated login keys or records.
A pending claim is distinct from an account. Only the configured email can
claim ownership. Two concurrent requests must still produce one owner.

## Browser handoff

The browser sends credentials only over HTTPS to its own configured origin.
Use JSON, camelCase and a no-store response for every identity endpoint. Never
put a token, password, setup code, secret or raw identity assertion in a log.
An error response has a stable code and a user-safe error string.

| Request | Success contract |
|---|---|
| GET /api/context | instance, env and origin only |
| GET /api/health | readiness only |
| GET /api/setup/status | mode (local/access/oidc), required (pending claim), branding.title |
| POST /api/setup/complete | local pending code, email and password. Consume the code and create the owner atomically. Sign in next |
| POST /api/login | local email and password. Rotate the session cookie and return ok |
| POST /api/auth/access/session | empty JSON object. Verify Access assertion before resolving the account or accepting a pending claim |
| GET /api/auth/oidc/start | redirect to the configured provider using state, nonce and PKCE |
| GET /api/auth/oidc/callback | exchange a valid code once, verify claims, issue session and return to the fixed home route |
| GET /api/me | id, email, displayName, locale, roles, isMasterAdmin and capabilities |
| POST /api/logout | revoke the server session and expire its cookie |
| GET /api/metadata | app list and runtime metadata filtered by Open and effective object privileges |

Access checks precede session lookup on every protected request, including
requests from loopback. Only health and context are exempt API routes in Access
mode. Require a deliberate sign-in after logout. A changed assertion invalidates
any previous session. Do not use a local password as a fallback in either SSO
mode. Treat a 401 as unauthenticated, 403 as forbidden and 409 as a state conflict.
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
by account, app, model and artifact. Protect dirty drafts on navigation, then
clear all private state on identity changes. Recheck grants on every operation.
