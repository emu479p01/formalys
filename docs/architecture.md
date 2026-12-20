# Foundation decisions

## Local identity boundary

A fresh path, lowercase instance ID and HTTPS name under .test identify one DEV database in the CLI simulator. The web binary uses its own origin grammar (see the 0.2.0 and 0.29.0 sections). Init reserves the file exclusively. A failed initialization can leave an empty file. Inspect it and choose a fresh path before retrying. Normal opens do not create missing databases. Store the file and its SQLite journal on a local filesystem in a directory controlled by the operator.

The CLI simulates identities. Operator creates an app and appoints its initial administrator. That administrator grants membership only within that app. Deployer and auditor are separate simulated system roles. Before introducing a network endpoint, replace actor arguments with authenticated identities, enforce app and environment scopes, verify TLS at both edge and origin, and isolate keys, storage and service accounts. The 0.29.0 proxy mode is the one place where the hop from proxy to origin is plain HTTP; it is limited to loopback. UAT and production promotion require independent approval of the exact same artifact.

## Deployment state

An artifact contains a title and version for one app. Applying it records bytes in SQLite. It executes no scripts, runs no migrations and never changes the binary. The preview checksum includes a database nonce, app, current revision and exact package bytes. This detects stale previews. It provides no proof of publisher identity. A copied database retains its nonce.

Each successful deployment appends a revision. Rollback copies the immediately preceding revision into a new row, so a second rollback can restore the deployment just undone. Historical versions stay reserved. No user data is reverted. A future migration mechanism needs snapshots, restore drills and a policy for writes made after deployment.

## Transaction and audit

SQLite serializes writers with BEGIN IMMEDIATE. The operation runs inside a savepoint. A rejection rolls back the operation before recording the reason. A failure to commit the audit rolls back the whole transaction. Even access checks take a writer lock. Audit returns the app's previous events, with the read itself recorded afterward. Event IDs are local to the database. Input failures before dispatch and unavailable storage can leave no audit event.

This design favors inspectability over throughput. History and audit grow without retention, and the audit command reads the full app history. Bound these before sustained use. Test concurrent writes, disk exhaustion, crash recovery and restore on synthetic fixtures before changing journal mode or storage engine.

## Release process

The workspace package version and Cargo.lock are prepared together on the work branch. The release tool updates VERSION and the changelog. Verify that VERSION matches the workspace package after each release. No remote is required for a local release.

## 0.2.0 web boundary

The web binary uses its own schema and an exclusive new file. It checks the instance, ENV and exact origin at startup. The CLI simulator remains separate. Use one server per web database and distinct hostnames, since cookies are not isolated by port. The host operator controls the database, certificate, private key and offline issuance command.

The operator issues a randomly generated 32-byte bearer key for one principal and one app. SQLite stores only the SHA-256 digest. Reissuing the key replaces that user's assignment and revokes all their sessions in one transaction. The browser exchanges the key for a random session token in a Secure, HttpOnly, SameSite=Strict host cookie. The server checks the digest and absolute 30-minute expiry on each request. Sessions persist across restarts until logout, rotation or expiry. A process accepts 20 failed login attempts per minute across the instance and holds at most eight sessions per user and 256 active sessions.

The frontend and API share an HTTPS origin. By default the listener binds only IPv4 loopback on the origin port, and every request must carry the configured authority (see 0.29.0 for other listen addresses). POSTs also require the exact Origin and JSON. No forwarded identity headers are trusted. Up to 16 requests enter the application at once. A blocking worker handles each SQLite operation through one serialized connection. Login, issue, logout and authenticated form save decisions are audited in the same transaction as their effects. Pre-authentication denials and failures before dispatch are outside the app history. App viewers can see usernames in the latest 50 events.

Each app has one current form. A revision protects against lost updates but does not preserve earlier definitions for rollback. Only a DEV designer may save. The server derives the app and role from the session, never from the form. The 0.1 deployment history applies only to the CLI sandbox.

Use synthetic data only. Before real deployment, validate resource limits and recovery under load, integrate identity lifecycle and operator audit, plan retention and backups, and implement controlled artifact promotion. There is no automatic database migration between these binaries.

## 0.3.0 records and membership

A verified 0.2 web database starts at SQLite user_version 0. An immediate transaction adds record storage, permission flags and event targets, then sets version 3. Reopening version 3 is idempotent. Other versions are rejected. Keep a private offline backup before upgrading. A downgrade requires restoring the backup.

Record values follow the ordered fields of the saved form. As long as a row exists, the backend forbids changing field definitions. A title edit advances the form revision, so an old record editor must reload before writing. Each row also carries an independent version. IDs are never reused. Record deletion is permanent. There is no bulk schema transformation or automatic mapping from EMU.

Search scans values within one app and folds ASCII case using SQLite. Boolean values match true or false. Paging limits response size, but large searches can still delay other requests on the single database connection. The synthetic checks do not establish a production capacity limit.

## 0.29.0 public origin

The origin is `https://HOST` or `https://HOST:PORT` with any lowercase DNS name, so a real name such as `forms.example.com` works as well as `.test`. Port 443 is refused, and an all-numeric last label is refused. Two listener modes exist. `serve --listen` serves HTTPS on a chosen address, which may be a LAN address. `serve-proxy` serves plain HTTP and is limited to loopback, so only a reverse proxy on the same host can reach it. Browsers still see HTTPS at the proxy, because the session cookie is `Secure`. `Host` and `Origin` are still matched exactly, and forwarding headers are never trusted. `origin-move` changes the stored origin of a stopped database, revokes all sessions and keeps the access keys. The schema does not change. Recipes and checks are in [public access](public-access.md).
