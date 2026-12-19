# Foundation decisions

## Local identity boundary

A fresh path, lowercase instance ID and HTTPS name under .test identify one DEV database. Init reserves the file exclusively. A failed initialization can leave an empty file. Inspect it and choose a fresh path before retrying. Normal opens do not create missing databases. Store the file and its SQLite journal on a local filesystem in a directory controlled by the operator.

The CLI simulates identities. Operator creates an app and appoints its initial administrator. That administrator grants membership only within that app. Deployer and auditor are separate simulated system roles. Before introducing a network endpoint, replace actor arguments with authenticated identities, enforce app and environment scopes, verify TLS at both edge and origin, and isolate keys, storage and service accounts. UAT and production promotion require independent approval of the exact same artifact.

## Deployment state

An artifact contains a title and version for one app. Applying it records bytes in SQLite. It executes no scripts, runs no migrations and never changes the binary. The preview checksum includes a database nonce, app, current revision and exact package bytes. This detects stale previews. It provides no proof of publisher identity. A copied database retains its nonce.

Each successful deployment appends a revision. Rollback copies the immediately preceding revision into a new row, so a second rollback can restore the deployment just undone. Historical versions stay reserved. No user data is reverted. A future migration mechanism needs snapshots, restore drills and a policy for writes made after deployment.

## Transaction and audit

SQLite serializes writers with BEGIN IMMEDIATE. The operation runs inside a savepoint. A rejection rolls back the operation before recording the reason. A failure to commit the audit rolls back the whole transaction. Even access checks take a writer lock. Audit returns the app's previous events, with the read itself recorded afterward. Event IDs are local to the database. Input failures before dispatch and unavailable storage can leave no audit event.

This design favors inspectability over throughput. History and audit grow without retention, and the audit command reads the full app history. Bound these before sustained use. Test concurrent writes, disk exhaustion, crash recovery and restore on synthetic fixtures before changing journal mode or storage engine.

## Release process

The workspace package version and Cargo.lock are prepared together on the work branch. The release tool updates VERSION and the changelog. Verify that VERSION matches the workspace package after each release. No remote is required for a local release.
