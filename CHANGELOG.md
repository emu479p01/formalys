# Changelog

Older upgrade steps (schemas 5 to 7 and the 0.7 backup checks) are in [docs/upgrades.md](docs/upgrades.md). Each entry lists what changed in that version.

## 1.0.1 — 2026-12-22

Faster GitHub Actions. The server behaves as in 1.0.0.

- A push to `develop` runs lint and all tests with cached dependencies. The installer, update, recovery and Docker suites run only when the push changes what they cover.
- A documentation or release commit starts no run on `develop`, a newer push stops the older run, and `master` no longer repeats checks that already passed.
- A release tag still runs every check from an empty cache.
- Password hashing is optimized in test builds, so account tests finish sooner.

## 1.0.0 — 2026-12-22

The first stable line: a new server that replaces the 0.x form studio.

**Fresh installs only.** 1.0.0 does not read or upgrade data from 0.x. It refuses a 0.x data folder or volume and leaves it unchanged. Keep 0.32 running for old data and install 1.0.0 beside it.

- **Accounts:** the first owner signs in with email and password. People join by invitation. SSO is optional and linked per person.
- **Access:** roles, duties and privileges decide what each person can read, create, change, delete, export or run. Rights are checked on the server for every request.
- **Designer:** tables, forms, menus, functions, views, charts, reports and permissions, with a preview of every change and ISV, LOC, DEV and CUS layers. Design changes happen in `DEV`; `UAT` and `PROD` receive packages.
- **Records:** search, filters, line items, attachments, drafts, CSV and XLSX import with a preview, and export.
- **Scripts:** functions and table events run in an isolated worker. Encrypted fields stay hidden from them unless the Master Admin names a field for a function.
- **Reports:** PDF with Thai text, views, charts and view tokens.
- **Operation:** Home and Compose kits, signed updates and rollback from the browser or the command line, backup, restore on another machine, data archive and mail settings.
- The 0.x web server, its tests and its documentation were removed.

Not in this version: backup and restore from the browser (use `formalys-home backup` and `restore`), the system information and database diagnostics pages, and the AI assistant.

## 0.32.0 — 2026-12-20

Instance updates from the browser for locally granted designers.

- The **Instance updates** panel checks releases, stages a signed download or uploaded bundle, and applies or rolls back an eligible version. It reconnects after a switch and shows the result.
- A supervisor manages updates through a local Unix socket. A separate audit log records update activity and survives rollback. Update access starts empty and must be granted locally to a designer with `update-operator grant USER APP`.
- Moving from 0.31 requires installing and selecting the 0.32 kit or image once. Browser rollback requires update-protocol-capable releases; use the stopped CLI to return to 0.31. See [upgrade notes](docs/upgrades.md).
- The web process and supervisor share a Unix user. Separate users and sealed execution are planned for a later version.
- CI now runs the Compose kit on a real Docker Engine, including an offline update.
- Repository docs are English only; the Compose guide was rewritten.

Checked with 282 Rust tests, the designer DOM suite, the browser update smoke (grant, upload, apply, rollback, failed-trial and crash recovery, revoke, audit), the CLI update test, the Home kit, recovery and Compose tests, live Docker Compose in CI, a security review and QA. Not run: a real browser session against a public release.

## 0.31.0 — 2026-12-20

Signed releases and updates without editing version numbers on the server.

- Releases are signed with Ed25519 (key 781da968342b1480, fingerprint 781da968342b14803b90549c881e38b57b4570c65c771144a52e5b42c10943b8) and published on GitHub Releases and ghcr.io.
- New update runner in the native and Compose kits: versions, update-check, update-fetch (online, or an offline bundle with --file), update-apply and rollback. The selected version lives in the data folder.
- An update is applied on the next start. If the new version fails its health check, the runner restores the database snapshot and starts the previous version.
- formalys-web gains --about and a readiness gate, so a new version serves only its health endpoint until the runner accepts it.
- CI builds, tests and signs releases; the image gets its version tag only after signing.
- Moving from 0.30: back up, install the 0.31 kit on the same data. There is no runner rollback to 0.30; reinstall the 0.30 kit and restore a backup.

Checked with 274 Rust tests, the update test (20 checks: update, rollback, failed-update recovery and rejected bundles), the Home kit, recovery and static Compose tests, and a security review. Not run on the build machine: live Docker Compose, real downloads from GitHub and the release workflow itself.

## 0.30.0 — 2026-12-20

Several Formalys instances, such as DEV, UAT and PROD, can now run side by side on one server, each with its own domain, port, state, keys, backups and Cloudflare Tunnel. The web binary has no code change and stays on web schema 10.

- **Instance and environment:** the launcher reads `FORMALYS_INSTANCE` (default `home`) and `FORMALYS_ENV` (`DEV`, `UAT` or `PROD`, default `DEV`) at `init` and stores them in `$STATE/config`. They cannot change later. A 0.29 config without these lines means `home`/`DEV`.
- **Separate state:** a non-`home` instance defaults to `$HOME/.local/share/formalys-<instance>`. Init refuses a directory that already belongs to another instance or holds non-Formalys files, and other commands no longer create a missing state directory.
- **Compose:** the project, and with it the state volume, defaults to `formalys-<instance>` (still `formalys-home` for the default instance). `FORMALYS_TUNNEL_METRICS_PORT` gives each tunnel its own metrics port.
- **Docs:** the README now covers what Formalys is, prerequisites, getting started and the latest update only. Older upgrade steps are in [docs/upgrades.md](docs/upgrades.md), tests in [docs/testing.md](docs/testing.md), the legacy CLI in [docs/cli.md](docs/cli.md), and the EMU comparison in [docs/parity.md](docs/parity.md). There is a new "Several instances on one server" guide in [docs/public-access.md](docs/public-access.md).

Checked with 271 Rust tests, the Home kit test (including UAT and PROD side by side), the recovery test, and the static Compose test with a staged two-instance run. Not run on the build machine: live Docker Compose, real tunnels and real-browser QA.

## 0.29.0 — 2026-12-20

Formalys can now run on your own server and be reached through Cloudflare Tunnel, Tailscale Serve or Caddy under a real domain. It is still a sandbox for synthetic data; production hardening is not part of this release.

- **Real-domain origins:** `ORIGIN` may be `https://HOST` or `https://HOST:PORT` with any TLD (`.test` still works). Port 443 is refused, so write the origin without a port. The CLI deployment simulator keeps `.test` only.
- **Listen address:** `serve CERT KEY --listen ADDR:PORT` chooses where HTTPS listens (default `127.0.0.1:<origin port>`).
- **Proxy mode:** new `serve-proxy [--listen ADDR:PORT]` serves plain HTTP on loopback only, for a proxy on the same host. Host and Origin are still matched exactly; `X-Forwarded-*` is never trusted; the cookie stays `__Host-` and `Secure`.
- **Move an instance:** new offline `origin-move NEW_ORIGIN` rebinds the database to a new origin and signs everyone out; access keys stay valid. No schema change (web schema 10).
- **Home launcher:** `FORMALYS_ORIGIN`, `FORMALYS_MODE` (`tls`|`proxy`) and `FORMALYS_LISTEN` are read at `init` and stored in `$STATE/config`; new `move-origin NEW` and `health` commands. Existing state without a config keeps the old defaults. Backups taken before a move still verify, with a note.
- **Compose kit:** `.env.example`, proxy mode, and an optional `cloudflared` service (`--profile tunnel`, pinned image, metrics on loopback). The healthcheck now runs `entrypoint.sh health` in both modes.
- **Login limit:** a correct key always signs in; the 20-per-minute cap now only applies to failed attempts, so one noisy client cannot lock out real users.
- **Exposure:** anyone who reaches a public URL reaches the sign-in page. Put Cloudflare Access or Tailscale ACLs in front of it, and keep to synthetic data.
- **Docs:** new [Public access](docs/public-access.md) guide with Cloudflare Tunnel, Tailscale Serve and Caddy recipes.

Not tested on the build machine: live Docker Compose, a real tunnel and real-browser QA.

## 0.28.0 — 2026-12-20

- Added operator commands `formalys-web sso-link-apply`, `sso-link-list` and `sso-link-revoke` to store, review and remove links between a corporate identity (issuer and subject) and an existing Formalys account.
- Links are stored only when every row of the mapping plan passes the 0.27 preflight checks plus two new checks for identities or accounts that are already linked; otherwise nothing is stored.
- Every link and unlink is recorded in the audit log without the corporate identity, and the list shows only a short fingerprint.
- A link is removed automatically when the account is re-issued to another app or role, or when an App Admin grants or revokes record editing.
- My access now shows a read-only **Corporate sign-in** row (Linked / Not linked). Sign-in still uses the Formalys key; SSO login is not enabled yet.
- Web database schema 10 adds the `sso_links` table; `sso-preflight` still reads schema 9 databases without changing them.

## 0.27.0 — 2026-12-20

- Added `formalys-web sso-preflight` for operators to check planned SSO account mappings using synthetic data on a stopped rollback-journal database or a consistent offline backup.
- The report identifies duplicate mappings, missing users or apps, and app or role mismatches by row number while keeping submitted identities and account details private.
- Added synthetic mapping plans and a guide for running the check. The check makes no network calls, never links accounts, leaves the database and login flow unchanged, and live SSO remains a separate step.

## 0.26.0 — 2026-12-20

- Added self-service **Active sessions** management inside the **My access** panel for every signed-in role (`designer`, `viewer`, delegated `editor`, `app-admin`) across `DEV`, `UAT` and `PROD`, on both unbound and shared-core apps.
- `GET /api/my-sessions` provides a separate, strictly read-only, scoped (`X-Formalys-Scope`) view of the current session's expiry (`expires_at`, `expires_in_seconds`) and count of **other** unexpired sessions (`other_active_sessions`) using a single transaction timestamp, with zero database writes, zero audit rows, and zero session identifiers or credentials exposed. `GET /api/my-access` remains read-only and unchanged.
- `POST /api/my-sessions/sign-out-others` requires an explicit strict JSON object `{"confirm": true}` (rejecting arrays, duplicate keys, unknown/target fields and malformed bodies with `422`), preserves the current session, expired rows, other accounts and the user's login access key, revokes only other unexpired sessions for the current account, and records one `sessions.revoke_others` audit row with `target = NULL`.
- The studio UI runs `GET /api/my-sessions` independently of `GET /api/my-access`, requires explicit inline confirmation before posting (with no automatic mutation retries), disables revocation while a refresh or revoke is in flight, preserves the in-flight revoke lock across panel close/reopen and same-account workspace reloads, handles `Escape` and focus safely, preserves unsaved Designer/Catalog/Records/import drafts (including across `401`/`412` recovery), and documents that browser tabs sharing the `__Host-formalys` cookie share the current session and that signing out other sessions does not rotate the login access key.
- Updated `README.md`, `docs/parity.md`, `docs/web.md` and `docs/web-contract.md` for `0.26.0`.
- Upgrade: web schema remains 9 with no migration, login/cookie changes, new grants, SSO or AI; a `0.19` through `0.25` database opens as is (take a stopped backup after upgrading; `0.18` or older upgrades to schema 9 on first open, so take an offline backup with the matching old kit first).
- Checked on synthetic data with 222 Rust tests, Designer DOM tests, 19 HTTPS smoke suites (including `my-sessions-smoke.py`), offline recovery, 7 static musl smokes, fresh Home and Compose kits, `test-home.sh`, and staged Compose config/entrypoint acceptance. Live Docker Engine and real-browser visual QA were not run.

## 0.25.0 — 2026-12-20

- Added an accessible, read-only **My access** panel in the studio masthead (`My access`) for every signed-in role (`designer`, `viewer`, delegated `editor`, `app-admin`) across `DEV`, `UAT` and `PROD`, on both unbound and shared-core apps.
- The panel shows the current session's user, application, instance, environment, role, effective capabilities (record write, App Admin view/manage, Designer edit/history), and per-layer editing access (`ISV`, `LOC`, `DEV`, `CUS` with plain-English reasons, or an unbound note).
- Backed by `GET /api/my-access`, which derives every field from the existing authoritative server checks for the current session only, rejects query parameters (`422`) and non-`GET` methods (`405`, `Allow: GET`), requires a valid `__Host-formalys` session cookie (`401`) and `X-Formalys-Scope` (`400`/`412`), omits sensitive fields and dormant layer grants, and writes nothing to the database or audit log.
- Opening, refreshing or closing **My access** preserves unsaved Designer, Catalog, Records and import-preview drafts, detects live role or grant changes with a draft-safe **Reload workspace** prompt, ignores stale async responses, scopes `Escape` to the panel, and returns keyboard focus to **My access** on close. Same-account `401`/`412` recovery now also preserves unsaved Records inputs and JSON/CSV import sources after rechecking write permissions.
- Updated `docs/parity.md`, `docs/web.md` and `docs/web-contract.md` for 0.25.0, keeping remaining EMU gaps, SSO and AI clearly documented as open/unscheduled.
- Upgrade: web schema remains 9 with no migration, new grants, login changes, SSO or AI; a 0.19 through 0.24 database opens as is (take a stopped backup after upgrading; 0.18 or older upgrades to schema 9 on first open, so take an offline backup with the matching old kit first).
- Checked on synthetic data with 215 Rust tests, Designer DOM tests, 18 HTTPS smoke suites (including `my-access-smoke.py`), offline recovery, static musl smokes, the Home and Compose kits, `test-home.sh`, and staged Compose config/entrypoint acceptance. Live Docker Engine and real-browser visual QA were not run.

## 0.24.0 — 2026-12-20

- In Designer, bound forms now show a read-only **Saved label overrides** inventory for the selected layer. It lists each saved local field label override with its current label, inherited label and source layer, stable field ID, owner layer, and a **Matches inherited** badge for redundant explicit overrides.
- Owner-defined fields (`ISV` is always empty) and options-only patches are excluded, and layers above the selected layer are never disclosed. Choose **Layer history** on any row to inspect or revert that field in the existing Layer history panel without losing unsaved draft edits or pending label reverts.
- The inventory uses one scoped read (`GET /api/layer-label-overrides?layer=<L>`) per layer instead of per-field requests, enforces the same designer role, session scope and revision rules as field provenance, writes nothing to the database or audit log, and adds no bulk write actions.
- Pending label reverts are now preserved across session-expiry (`401`/`412`) draft recovery, and stale inventory responses or errors from earlier layers or revisions are ignored.
- Closing **Layer history** during a refresh returns keyboard focus to **Refresh** when the original row is unavailable.
- Upgrade: the web schema stays 9 and 0.24 adds no migration, role, permission or grant, so a 0.19 through 0.23 database opens as is. Take a stopped backup with the 0.24 kit after upgrading. An installation still on 0.18 or older is upgraded to schema 9 on first open: stop Formalys and take an offline backup with the matching old kit first, and keep that kit.
- Checked with 210 Rust tests, Designer DOM tests, 17 HTTPS smoke suites (including the new label-overrides suite), the Native kit, offline recovery, the staged Compose configuration and the Compose entrypoint on synthetic data. Docker Engine and real-browser QA were not run.

## 0.23.0 — 2026-12-20

- In Designer, open **Layer history** and choose **Use inherited label** to remove a local label override. Review the change in your draft and select **Save revision** to apply it. Typing a new label cancels the pending change.
- Later label edits in lower layers now flow through the restored field, and so do later core upgrades. Choice options, field IDs, records and other overrides stay intact. Existing layer permissions and audit rules apply.
- **Keep draft for review** refreshes the latest revision after a conflict and preserves pending label changes and unrelated edits. A failed History refresh no longer makes a successful save appear to fail.
- API clients can read `inherited_label` from field provenance and submit field IDs in `inherit_labels` on a layered form save. A non-empty list returns the form through the selected layer. Omitting the list preserves existing behavior.
- Upgrade: the web schema stays 9 and 0.23 adds no migration, role, permission or grant, so a 0.19, 0.20, 0.21 or 0.22 database opens as is. Take a stopped backup with the 0.23 kit after upgrading. An installation still on 0.18 or older is upgraded to schema 9 on first open: stop Formalys and take an offline backup with the matching old kit first, and keep that kit. Verify or recover a schema 8 backup only with the 0.18 kit.
- Checked with Rust tests, DOM tests, 16 HTTPS smoke suites (including the new label-inherit suite and updated provenance suite), the Native kit, recovery, the staged Compose configuration and the Compose entrypoint on synthetic data. Docker Engine and real-browser QA were not run.

## 0.22.0 — 2026-12-20

- New read-only Layer history for Designers. In a layered app, the "Layer history" button beside a field's owner badge opens a panel that shows how that field is built up layer by layer, from the layer that owns it to the layer you have selected: for each layer whether it defines the field, patches it or leaves it alone, any label override, options added and options that were already present, and the result after that layer. The panel ends with the effective label and the layer it comes from, and the layer each option comes from.
- The history stops at the selected layer. Layers above it are never shown, and a field that is only added by a layer above the selected one, a field of another app and a field that does not exist all get the same "unknown field" answer, so the panel does not reveal what lies above your layer.
- The history describes the saved form and shows its revision. A field you have not saved yet has no history (the button is disabled), the panel notes when you have unsaved changes, and if the form was saved elsewhere in the meantime the panel says it is out of date and asks you to reload.
- Designers only, in DEV, UAT and PROD, for the app of the current session. The button is not shown to other roles. It writes nothing: no forms, layers, records, views or audit events, and no new permission or change to who can do what. Apps that are not layered show "form is not layered". The panel works with the keyboard and on narrow screens (360px).
- For integrators: `GET /api/field-provenance?layer=L&field=ID` returns the same history (Designer role, scope header required, optional revision header; other methods are refused). `GET /api/form` for a layered app now also says inside `layers` whether the history is available to the current user (`layers.history`); clients that send the form back keep working.
- Upgrade: the web schema stays 9 and 0.22 adds no migration, so a 0.19, 0.20 or 0.21 database opens as is. Take a stopped backup with the 0.22 kit after upgrading. An installation still on 0.18 or older is upgraded to schema 9 on first open: stop Formalys and take an offline backup with the matching old kit first, and keep that kit. Verify or recover a schema 8 backup only with the 0.18 kit.
- Checked with Rust tests, DOM tests, 15 HTTPS smoke suites (including a new provenance suite with read-only and hidden-layer checks), the Native kit, recovery, the staged Compose configuration and the Compose entrypoint on synthetic data. Docker Engine and real-browser QA were not run.

## 0.21.0 — 2026-12-20

- New operator command `core-change-impact CORE VERSION` for one DEV instance. Before moving apps to another version of a shared core, the operator sees in one report every app bound to that core and whether moving it to the target version is Safe, Blocked or Unchanged, for an upgrade or a rollback.
- The report gives the number of apps in each outcome and groups blockers into data, views, layers and unsupported, each with the number of apps and blockers and a step to take. Each app lists its current version, app revision, direction and every blocker with the field, label, option and layer involved and counts of affected records or saved views. The verdict per app is the same as in Designer's Installed versions panel and `core-change-preview`.
- The command is read only and operator only. It writes nothing: no previews, tokens, bindings, forms, records, views or audit events. It runs in DEV only (UAT and PROD are refused), an unknown core version is refused, and apps bound to other cores or to no core are never read or listed. There is no web page, no new permission and no change to who can do what.
- The report is a snapshot. It applies nothing and there is no bulk apply: move one app at a time with `core-change-preview APP CORE VERSION` and `core-change-apply TOKEN`, which check the app's version and revision again. Run the report again after a change to see the current state.
- Limits: at most 1000 apps bound to one core. With more, the command stops before assessing any app. The report shows field IDs, labels, option names and counts from the form definitions only, never record values, saved-view names or tokens.
- Upgrade: the web schema stays 9 and 0.21 adds no migration, so a 0.19 or 0.20 database opens as is. Take a stopped backup with the 0.21 kit after upgrading. An installation still on 0.18 or older is upgraded to schema 9 on first open: stop Formalys and take an offline backup with the matching old kit first, and keep that kit. Verify or recover a schema 8 backup only with the 0.18 kit.
- Checked with Rust tests, DOM tests, 14 HTTPS smoke suites (including a new impact-summary suite with Designer and command-line parity, read-only and redaction checks), the Native kit, recovery, the staged Compose configuration and the Compose entrypoint on synthetic data. Docker Engine and real-browser QA were not run.

## 0.20.0 — 2026-12-19

- Before the operator changes an app's core version, a signed-in DEV designer of that app can assess any installed version in Designer under **Installed versions**: an upgrade to a newer version or a rollback to an older one. The current version is marked and cannot be selected.
- The assessment is read only. It writes nothing: no previews, tokens, bindings, forms, records, views or audit events. Designer has no apply button. The operator still issues and applies the change with `core-change-preview` and `core-change-apply TOKEN` from the command line, and the permissions are unchanged.
- The result is Safe or Blocked and lists every blocker, not only the first. Each blocker names the field, label, option and layer involved, with counts of affected records or saved views and a step to take: layer conflict, removed field with values, removed field in a saved view, type changed, removed option with values, removed option in a saved view, and required field without values. The verdict matches the command line: when the CLI refuses a change, the first blocker shows the same message.
- A local layers block shows LOC, DEV and CUS for the app: a core change always keeps them, with the number of fields and patches each layer has, the field IDs the change touches and whether the layer conflicts.
- The panel shows field IDs, labels, option names and counts from the form definitions only. It never shows record values, saved-view names or data from other apps.
- The assessment covers the published form, not an unsaved draft; save first to include draft changes. After a save, another designer's publish or a change of the bound version, the panel marks the assessment out of date and hides the outcome until you refresh it. Assessing never discards the draft.
- Upgrade: the web schema stays 9 and 0.20 adds no migration, so a 0.19 database opens as is. Take a stopped backup with the 0.20 kit after upgrading. An installation still on 0.18 or older is upgraded to schema 9 on first open: stop Formalys and take an offline backup with the matching old kit first, and keep that kit. Verify or recover a schema 8 backup only with the 0.18 kit.
- Checked with Rust tests, DOM tests, 13 HTTPS smoke suites (including a new impact suite with command-line parity and read-only checks, and upgrades from 0.16, 0.17 and 0.18 databases), the Native kit, recovery, the staged Compose configuration and the Compose entrypoint on synthetic data. Docker Engine and real-browser QA were not run.

## 0.19.0 — 2026-12-19

- Move a published ISV core between Formalys installations. `core-export` writes a `formalys.core.v2` JSON package with the core's lineage identity, name and published ISV definitions through the requested version. `core-import` installs it on the receiving instance and `core-list` shows the installed versions. The operator runs `core-export`, `core-import`, `core-change-preview` and `core-change-apply` locally against the installation's private database, in DEV.
- Packages carry form titles and field definitions only. Records, saved views, LOC/DEV/CUS overlays, app bindings, keys, grants and audit history stay in their own database. Review a package before sharing it with another site.
- An import is accepted only when one history is an exact prefix of the other under the same lineage identity. A reused name with a different lineage, a changed definition at an existing version, or divergent histories is refused. Field IDs such as `isv.asset.state` stay stable across installations.
- Limits: 128 definitions and 4 MiB per package, and at most 32 KiB per definition in its canonical (normalized) form. Publishing now applies the 32 KiB limit to the canonical form. A core version that an earlier release stored over that size cannot be exported. The export fails with a 413 that names the version.
- Bind, upgrade or roll back one app with `core-change-preview` and `core-change-apply TOKEN`. The preview shows the app revision, record count and the added, removed or changed fields, options, labels and required flags. The token is private and single-use. It expires after 10 minutes, a newer preview for the same app replaces it, and an apply attempt consumes it even when the change is then refused.
- Rollback to an earlier installed core version is impact-checked. It is blocked when an overlay depends on a field that would disappear, a stored record or saved view uses a removed field or choice, or the target requires values that existing records lack. A successful change publishes a new form revision and is audited. Earlier history and stored data stay, and other apps keep their bindings. Rollback works on one app's binding only. It does not undo other changes in the installation, so returning the whole instance to an earlier state still means restoring a backup.
- In Designer, a signed-in DEV user can compare installed versions of the app's current core under **Installed versions**. The operator issues and applies the token.
- Upgrade: the first open with 0.19 upgrades web schema 8 to 9 in one transaction, including when an operator command opens the database before the server starts. Before that, stop Formalys and take an offline backup with the 0.18 kit, and keep the 0.18 kit. After upgrading, check a bound app and take a fresh stopped backup with the 0.19 kit.
- Use the kit that matches the backup schema to verify or recover it: the 0.18 kit for schema 8 backups, the 0.19 kit for schema 9. Going back to 0.18 means recovering the pre-upgrade backup with the 0.18 kit, and everything changed after that backup is lost. Recovery now also clears pending core change previews in the recovered copy, as well as sessions and import previews.
- Checked with Rust tests, DOM tests, 12 HTTPS smoke suites (including a two-instance portable core run and upgrades from 0.16, 0.17 and 0.18 databases), the Native kit, recovery and the staged Compose entrypoint. Docker Engine and real-browser QA were not run.

## 0.18.0 — 2026-12-19

- Share a versioned ISV form core across apps in the same Formalys instance. Each app explicitly binds to a core version and keeps its own LOC, DEV, and CUS overlays, records, saved views, permissions, and history.
- Designer shows which layer owns each field and enforces layer permissions. Records and reports use the effective form after applying ISV → LOC → DEV → CUS in order.
- Authorized operators can preview a core binding or upgrade for each app, then apply it in DEV. Apply checks the app revision and compatibility again before updating the binding and effective form together.
- Before running any 0.18 command that opens an existing database, stop Formalys and take an offline backup with the current version's kit. Formalys upgrades web schema 7 to 8 in one transaction. Use the matching 0.17 kit to recover a pre-upgrade backup.
- Cross-instance core package transport and core-version rollback are deferred.

## 0.17.0 — 2026-12-19

- Formalys Web upgrades to schema 7 and gives each form field a stable ID. Record values, saved views and form history follow those IDs as the field order changes.
- In Designer, you can reorder existing fields and insert optional fields anywhere, even when the form has records. Existing values stay with their fields, and the new fields are blank in existing records.
- Before starting 0.17 on an existing database, stop every older server and make a private offline backup. Keep that backup until you have verified the upgrade. The database upgrades in one transaction on first start. To roll back to 0.16, restore the pre-upgrade backup before starting the older server.
- Some legacy saved views may need to be recreated if earlier changes in field order or labels make their original field references ambiguous.

## 0.16.0 — 2026-12-19

### Added
- Designer: compatible form changes while records exist. You can rename fields, make required fields optional, append choice options and append optional fields. Stored records get `null` for each new field in the same transaction. Web schema stays 6.
- Restore follows the same rule against the current form.
- The Designer shows a note when the app has records and disables the edits the server would refuse.
- `scripts/designer-evolve-smoke.py` HTTPS smoke.

### Changed
- Removing, reordering, changing a kind, making a field required and changing existing choice options still return 409 "fields locked while records exist".

### Fixed
- Review follow-ups: the first new field cannot move above saved fields, an empty filtered Records list no longer unlocks the Designer, controls stay locked until the record count is known, and the restore docs describe row padding.

## 0.15.0 — 2026-12-19

### Added
- App Admin viewer lifecycle in DEV: `POST /api/members/manage` with `create`, `rotate` and `remove`, for DEV app-admins only. Web schema stays 6.
- The access key is returned once and shown in a one-time key box. It is never stored in plain text, logged or audited, and it is hidden when printing.
- Rotate and remove sign the viewer out immediately (sessions are deleted in the same transaction). Remove also drops that viewer's open import previews.
- Limits: at most 50 members per app; a generic 409 for names already taken; designers, app-admins, yourself and other apps' users are never touched.
- Audit: `member.create`, `member.rotate_key`, `member.remove` and `member.manage`, without keys.
- `scripts/members-smoke.py` HTTPS smoke.

### Fixed
- Review follow-ups: plain-viewer 403 test, remove rolls back on an unexpected row count, copy-key failure is reported, and the shown key is cleared when its viewer is removed.

## 0.14.0 — 2026-12-19

- Import records from a CSV file in Records with a two-step preview and atomic append-only apply (`POST /api/import-csv`). Existing records are untouched, and every row is validated before anything is written.
- Supports RFC 4180 CSV with optional UTF-8 BOM, CRLF or LF line endings, quoted commas and `""` escapes, up to 100 rows and 24,000 bytes. Headers match the current form's field labels, with an optional leading `ID` column ignored so 0.9 CSV exports can be re-imported directly.
- Handles text, choice, date, number, checkbox (`Yes`/`No`/`true`/`false`/`1`/`0`) and reference (`#id` or `id`, verified against existing records in the same app). Only DEV writers (designers and granted editors) can import; viewers, app-admins without editor, UAT and PROD are refused with 403.
- Reuses `import_previews` on web schema 6 (no schema migration needed) with a `"csv:"` digest prefix so JSON and CSV preview tokens cannot be cross-replayed. Every preview and apply is audited as `record.import_csv.preview` / `record.import_csv.apply` without CSV text or cell values.

## 0.13.0 — 2026-12-19

- Save the current search, sort and field filter under a name in Records so anyone using the app can reopen it from the Views menu. Up to 20 saved views are stored per app, and the report lists the active view under "View".
- Only DEV designers can create or delete saved views; viewers, app-admins, UAT and PROD can list and apply them. Choosing "All records" returns to the unfiltered list, and unsaved record edits or import previews are guarded before switching views.
- Web schema upgrades automatically to version 6 (adding `saved_views`) without changing existing records or form history. Views whose sort or filter no longer fit after a form change appear as "(needs update)" until the form matches again or the view is deleted.
- The Home launcher's `verify-backup` and `recover` now match the schema version of the sibling binary instead of hard-coding schema 5, and preserve saved views on recovery. Every view create and delete is recorded in the audit log without view names, search text or filter values.

## 0.12.0 — 2026-12-19

- Click a value in the report summary, such as an option, Yes, No or Blank, to show only the records with that value. The Records list, the report, its summary and the CSV download all follow the same filter, search and sort.
- A "Clear filter" chip in Records shows the active filter and removes it. The report lists it under "Field filter".
- While a record edit or import is unsaved, filtering from the report is refused with a message so nothing is lost. Closing the report now always returns focus to the Report button.
- The records and report APIs accept optional `field` with `value` or `blank=true`; the filter is not written to the audit log. The database schema is unchanged.

## 0.11.0 — 2026-12-19

- Click any column header in Records to sort by it; click again to reverse. Blank values always come last, and the sort stays while you page and search.
- The printable report and the CSV download use the same sort and search as the Records list. Sorting from inside the report re-sorts the list too, and an open, unsaved record edit is kept rather than discarded.
- Numbers and references sort numerically, Yes/No puts No first, and text sorts without regard to case. The default remains newest first.
- The records and report APIs accept optional `sort` and `dir`; the summary does not. The database schema is unchanged.

## 0.10.0 — 2026-12-19

- The report panel now shows a summary: for each choice and Yes/No field, a bar chart with the count and share of each value across all matching records, including values with no records, blanks and values from older options.
- The summary counts up to 10,000 matching records, so it still works when the report itself is over the 250-record limit. Larger searches are refused rather than counted in part.
- Charts are drawn without any external library and print above the report table in black and white.
- Each summary is recorded in the audit log as `report.summary` without the search text, values or labels.

## 0.9.0 — 2026-12-19

- Download the record report as a CSV file from the report panel. It uses the same search, permissions and 250-record / 2 MiB limits as the printable report, and larger results are refused rather than cut short.
- The file is UTF-8 with a byte order mark, so Excel shows Thai text correctly. Every cell is quoted and lines end with CRLF.
- Cells that start with `=`, `+`, `-` or `@` get an apostrophe so spreadsheets do not run them as formulas. Numbers in number fields stay numeric.
- Each export is recorded in the audit log as `report.export` without the search text or record values. The file may contain personal data, so store and share it carefully.

## 0.8.0 — 2026-12-19

- Open a printable report from Records using the current search. It lists every matching record, newest first, with the app, environment, form title, revision and filter. Print it or save it as PDF from the browser.
- Any signed-in reader of the app can open a report, including viewers and read-only UAT and PROD. The database schema stays the same.
- A report holds up to 250 records and 2 MiB. Larger results are refused rather than cut short; narrow the search and try again.
- Opening a report is recorded in the audit log without the search text or record values.

## 0.7.0 — 2026-12-19

- Verify trusted offline Home database backups before recovery on Native and Compose.
- Recover a schema 5 database to a new private directory. Existing files are left in place. The recovered copy clears sessions and import previews.
- Review restored accounts and grants before activation. Recovery needs the matching Home designer key and does not replace TLS or key backups.
- License Formalys under MIT and include the copyright and permission notice in both Home kits and the Compose image build.

## 0.6.0 — 2026-12-19

- Add an optional Linux x86-64 Docker Compose kit for the synthetic Home sandbox. The native kit remains available.
- Keep HTTPS on loopback and persist the database and credentials in a separate Docker volume. Native data is not migrated automatically.
- Include a Thai operator guide and a Docker acceptance script for local verification.

## 0.5.0 — 2026-12-19

- Designers can browse saved form revisions and compare titles, fields and options. History starts from the current form when upgrading, with no earlier history invented and no actor recorded for that first snapshot.
- DEV designers can restore a previous form as a new revision. Stale requests and incompatible field changes are blocked. Records and catalog settings are preserved.
- Stop the server and make a private backup before upgrading the web database to schema 5. Returning to 0.4 requires the pre-upgrade backup.

## 0.4.0 — 2026-12-19

- Customize the app catalog and menus, and design choice and record reference fields.
- Export JSON and preview transactional imports with reference remapping and replay protection.
- Upgrade the web database to schema 4. Stop the old server and make a private backup first.
- Package a Linux x86-64 Home sandbox with loopback HTTPS, SSH forwarding instructions and lifecycle tests. Use synthetic data only.

## 0.3.0 — 2026-12-19

- Create, edit, search and delete records from saved forms in the local web studio. Each page shows up to 20 records.
- Validate four field types, reject stale writes and lock field definitions while records exist. Title edits remain available.
- Let DEV app administrators grant and revoke editing for existing viewers within their app. Permission changes apply to active sessions. UAT and PROD simulations stay read-only.
- Upgrade the 0.2 web database transactionally after checking its identity. Stop older servers and make a private offline backup before opening it. No production deployment or EMU migration is included.

## 0.2.0 — 2026-12-19

- Design and preview one form per app in a local HTTPS studio. Reorder fields, mark them required and review activity.
- Sign in with app-scoped access keys. Rotating a key revokes existing sessions. DEV designers can save revisions while viewers and simulated UAT and PROD users have read-only access.
- Compare conflicting edits before saving. Recover an unsaved draft in the same tab after signing back in as the same designer.
- Keep CLI simulations separate from web databases. This release uses synthetic data and does not provide production hosting, record submission or EMU migration.

## 0.1.0 — 2026-12-19

- Try app creation, scoped membership and access checks with simulated actors in a local Rust and SQLite DEV sandbox.
- Preview and apply inventory packages, inspect JSON audit events and roll back to the preceding artifact without changing the executable.
- Run the synthetic CLI benchmark and consult the EMU feature matrix for migration gaps.
- Use synthetic data in trusted local directories only. Authentication, web hosting, EMU imports and production promotion remain outside this release.

