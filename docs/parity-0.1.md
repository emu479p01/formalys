# Formalys 0.1.0 parity research against EmuFramework 1.4.8

> Archived CLI study with later web addenda. The matrix describes 0.1.0. See the [current Formalys comparison](parity.md) for the web application.
## Scope and method

- **Formalys 0.1.0** implements the local DEV [command contract](../CONTRACT.md).
  The matrix distinguishes contract coverage from full EMU equivalence. The fixture
  sketches below are specifications. For executed cases see [CLI tests](../tests/cli.rs),
  [transaction tests](../tests/transactions.rs) and [package tests](../src/package.rs).
  Rollback takes the current revision. Only commands dispatched with valid identifiers
  against an open database reach the app audit log.
- **EmuFramework reference:** read-only inspection of source, tests and docs at commit
  `767906e96bc5d60b5a7220867aa6c78f474c66ba` (reported package version `1.4.8` in
  `packages/core/src/index.ts:1` and `README.md`). No runtime data, databases, logs,
  secrets or `.doxbev` state were inspected. No tests were run there.
- **No incident attribution:** this document records behavior present in the inspected
  code and contract only. It does not infer or claim any incident cause.
- **Status legend for 0.1.0:** **C** = directly representable in the CLI contract;
  **P** = partial conceptual analog with different semantics; **O** = absent from
  0.1.0 scope (do not expect or emulate unless the contract changes).

## Parity matrix (summary)

| Area | Status in Formalys 0.1.0 | EmuFramework reference (evidence at `767906e`) | Formalys expected behavior and synthetic fixture target |
|---|---|---|---|
| Layers | **O** | `SYS/ISV/LOC/DEV/CUS` precedence and extensions: `packages/core/src/metadata/types.ts:66-67,101`, `registry.ts:252-254`; selected-model packages: `packages/server/src/metadataPackage.ts:8-15,56-125`, `docs/deployment-and-isv-licenses.md:7-18` | No layer/model field exists. Package keys are exact `schema,app,version,title` (`CONTRACT.md:15`); reject extra `layer`/`model`. Fixture: schema-extra rejection test. |
| Designer | **P** | Web Designer CRUD, validation, preview/apply, model import/export: `packages/server/src/designer.ts:148,316,553,628,644,692,727,809,838`; change sets: `packages/core/src/metadata/changeSet.ts:42-119` | Only package preview/apply/rollback exists; no metadata authoring or artifact catalog. Fixture: preview/apply/rollback revision flow and byte/app/revision recheck. |
| UI | **O** | Vue router/pages/components: `packages/client/src/router.ts:27-77`; form/draft UI: `views/FormPage.vue:68`, `views/ListPage.vue:145-146` | CLI-only stdout/stderr contract; no browser pages. Fixture: stdout purity, stderr `DEV instance domain` context, no path/token/body leakage. |
| Data lifecycle / import variants | **O** (P only for package revision history/audit) | CRUD + hooks/events: `packages/core/src/data/context.ts:34-206`, `hooks.ts`, `events.ts`; drafts: `packages/server/src/recordDrafts.ts:12-48`; CSV/XLSX import-export: `importExport.ts:145-313`; Data Entities `.xlsx`/manifest `.zip`: `dataEntities.ts:48-120,166-234`; app data replace: `appDataManagement.ts:67-235` | No business records, CSV/XLSX/ZIP import variants, drafts or archive. Fixture: rejected-command audit persistence and DB reopen; package/version history only. |
| Permissions | **C** (small fixed actor model) | Role→Duty→Privilege + app visibility: `packages/core/src/security/policy.ts:38-78`, `packages/server/src/server.ts:539-580,823-981`; admin-only executables: `executableGuard.ts:1-92`; user admin API: `userSecurity.ts:69-120,151-251` | Fixed simulated actors `operator/deployer/auditor` plus per-app `ADMIN`/member. Fixture: self-grant refusal, unknown actor/app refusal, member `access` only own role/revision, admin-only grant. |
| Encryption | **O** (secret redaction **C**) | AES-256-GCM key file: `packages/core/src/security/fieldEncryption.ts:1-57`; encrypted-field guards/masking: `metadata/types.ts:52-53`, `data/context.ts:254,270-278`, `server.ts:120-123,627-643`; drafts encrypted: `recordDrafts.ts:18-43`; SMTP password encrypted: `integrationServices.ts:242-254` | No field encryption or key management in contract. Only explicit rule: never log file paths, tokens or package bodies (`CONTRACT.md:19`). Fixture: audit/stderr redaction after a rejected `apply`. |
| Scripts | **O** | `script`/`function` executed via `new Function`: `packages/core/src/kernel.ts:671-755`; only framework admin may change executables: `executableGuard.ts:1-92`; synchronous lifecycle hooks: `hooks.ts:17-25`; async function mode/services: `kernel.ts:706-755`, `server.ts:1044-1056` | No script/function artifacts and no code execution. Exact package JSON must reject `script`/`code`/hooks. Fixture: extra-key package rejection plus “no external side effects” assertion. |
| Jobs | **O** | Archive scheduler + `FW_DataJob`: `packages/server/src/archive.ts:71-88,186-236`; staged entity-import cleanup: `dataEntities.ts:131-169,198-234`; async actions: `server.ts:1044-1056`; update/restore jobs: `systemMaintenance.ts:45-97,328-431` | Commands are synchronous; no queue, timer, retry or background worker in contract. Fixture: deterministic sequential preview/apply/rollback and reopen; interrupted-call state is simply last committed DB state. |
| Reports | **O** | PDF reports with parameter checks and 1,000-row cap: `packages/server/src/reports.ts:20,453-507`; views/charts with permissions and CSV cap: `views.ts:234-437`; report designer: `packages/client/src/views/report-designer/ReportEditPage.vue` | No PDF/report/view/chart commands. `auditor audit` is line-oriented JSON, not a report engine. Fixture: unknown command/arity failure and one-JSON-object-per-line audit output. |
| Licensing | **O** | Offline Ed25519 ISV licenses, install identity, immutable trust, monotonic renewal, read-only on invalid/expired: `packages/core/src/licensing.ts:5-92`, `appModels.ts:1-34`, `docs/deployment-and-isv-licenses.md:24-68` | No license key, expiry, identity binding or read-only mode. Version is a package integer; rollback creates a new revision and versions still strictly increase (`CONTRACT.md:13,15`). Fixture: v1→v2→rollback→new revision, re-apply old version rejected. |
| Approvals | **C** (preview/apply gate) / **O** (AI/typed approvals) | Preview token (10 min, actor-bound, max 3) + human confirmation + high-risk flag: `designer.ts:162-190,553-672`; AI token scopes and human approval inbox: `aiApi.ts:85-215`; typed `RESTORE`: `systemMaintenance.ts:392-431`; typed app-name replace: `appDataManagement.ts:277-312` | `deployer preview` prints sole token line; `apply` rechecks exact bytes, app and revision. No AI token, no TTL or typed phrase in contract. Fixture: stale bytes/app/revision and bad token rejected; valid apply consumes/invalidates reuse by revision change. |
| Deployment | **P** (single package) / **O** (container/model promotion) | Docker-only production and `/data` paths: `packages/server/src/main.ts:13-17`, `Dockerfile`, `docker-compose.yml`; updater/rollback: `updater.ts:297-470`; model package vendor/promotion preserving DEV/CUS: `metadataPackage.ts:56-125`, `designer.ts:539-552` | Package validation limits and deployer apply/rollback only; no models, layers, containers or updater. Fixture: boundary tests for 16384 bytes, title 1–80 trimmed non-control, version 1..2147483647, exact keys, URL validation, no external effects. |
| Backup | **O** | `.emubackup` components/validation/limits: `systemMaintenance.ts:17-23,175-275,373-431`; app-data `.emuappdata` export/replace: `appDataManagement.ts:67-235`; archive payload/restore: `archive.ts:121-284` | No backup/restore/export commands. Local DB file is the state; `init` is new-DB-only. Fixture: existing DB rejected by `operator init` without byte changes; reopen preserves deployments/audit. |
| Integrations | **O** (external calls forbidden) | Function HTTP with SSRF/redirect/size guards and SMTP: `packages/server/src/integrationServices.ts:11-18,106-219,226-301`; AI API/view tokens: `aiApi.ts`, `views.ts:403-437`; updater via Docker proxy: `docker-compose.yml`, `updater.ts:36-104` | `No external side effects` (`CONTRACT.md:15`). `HTTPS_URL` is a validated identifier, never a network target. Fixture: URL grammar cases and offline operation with unresolvable host. |

---

## Detailed categories and synthetic fixtures

All fixture commands use the positional CLI:
`formalys DB INSTANCE HTTPS_URL ACTOR COMMAND APP [ARGS...]` (`CONTRACT.md:4`).
Shared fixture setup (run in a throwaway temp directory; identifiers satisfy
`[a-z][a-z0-9_-]{0,47}`):

```sh
FIXTURE=$(mktemp -d) || exit 1
DB="$FIXTURE/formalys.db"
INSTANCE=dev1
URL=https://dev1.formalys.test
```

Use a valid package file `orders-v1.json` with exactly four keys:
`{"schema":1,"app":"orders","version":1,"title":"Orders"}`.
Expected stderr context on every normal reply and failure is `DEV`, `dev1`, and
`dev1.formalys.test`; failures use a non-zero exit and stderr, normal replies use
stdout (`CONTRACT.md:15`).

### 1. Layers

**EmuFramework evidence.** Layer order is `SYS → ISV → LOC → DEV → CUS`
(`packages/core/src/metadata/types.ts:66-67`). An extension may only target a
strictly lower layer (`types.ts:101`, enforced at `metadata/registry.ts:252-254`),
and model placement is validated against the app manifest
(`registry.ts:364-377,389-558`). Selected-model deployment packages have
`schemaVersion: 2` and scope `{type:"models", app, mode:"vendor"|"promotion", models}`
(`packages/server/src/metadataPackage.ts:8-15,22-36,56-78`); vendor updates cannot
select DEV/CUS, model layer changes are rejected, omitted artifacts are replaced
inside selected models, and physical tables/columns are never dropped
(`metadataPackage.ts:81-125`, `docs/deployment-and-isv-licenses.md:7-18`).

**Formalys expected behavior.** The contract has no layers, models, or inheritance.
`deployer preview` must reject JSON containing any key other than
`schema, app, version, title`, including a `layer`, `models`, or `model` key.
There is no “customer layer preserved” behavior; each app is a flat deployment
namespace.

**Synthetic fixture.**

```sh
formalys "$DB" "$INSTANCE" "$URL" operator init system
formalys "$DB" "$INSTANCE" "$URL" operator create orders alice
printf '%s' '{"schema":1,"app":"orders","version":1,"title":"Orders","layer":"CUS"}' > "$FIXTURE"/bad-layer.json
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/bad-layer.json
# expected: non-zero exit, stderr failure with DEV/instance/domain; stdout empty; audit records rejection
```

Also preview the valid four-key file and assert success. Confirm an app named
`orders` and another app `billing` never share grants or revisions.

**Coverage and gaps.** Covered in 0.1.0: flat app isolation and exact package
shape rejection. Gap: no layer precedence, extension rules, model identity, or
vendor/promotion preservation.

### 2. Designer

**EmuFramework evidence.** Web Designer endpoints are registered in
`packages/server/src/designer.ts:148`; artifact list/catalog and per-artifact
CRUD are at `designer.ts:316,381,692,727,809`; model/app package export at
`designer.ts:515-552`; package import preview at `designer.ts:553-626`; change-set
validation and apply at `designer.ts:628-672`; orphan purge at `designer.ts:675-689`;
model delete at `designer.ts:838,889`; reload at `designer.ts:907`. Validation
compiles previews without executing scripts (`packages/core/src/kernel.ts:655-665`),
and change-set previews compare canonical JSON and mark stale revisions/high-risk
operations (`packages/core/src/metadata/changeSet.ts:24-119`). The client Designer
pages and editors live under `packages/client/src/views/designer/`
(`DesignerPage.vue`, `DesignerEditPage.vue`, `ActionsEditor.vue`, `ViewEditor.vue`,
`TranslationEditor.vue`, `AiProposalsPage.vue`).

**Formalys expected behavior.** Only the package deployment loop is in scope:
deployer `preview` validates a package against the currently bound DB/app and
returns an opaque token as the **sole stdout line**; `apply` re-checks exact bytes,
app and revision and deploys; `rollback` takes the expected revision and creates
a new revision with the previous deployed artifact (`CONTRACT.md:11-13`). There is
no artifact CRUD, schema sync, metadata revision hash, or UI authoring API.

**Synthetic fixture.**

```sh
formalys "$DB" "$INSTANCE" "$URL" operator init system
formalys "$DB" "$INSTANCE" "$URL" operator create orders alice
cp "$FIXTURE"/orders-v1.json "$FIXTURE"/orders-v1-copy.json
TOKEN=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/orders-v1-copy.json)
# expected: TOKEN is the only stdout line (no prompt/banner/log), nonzero exit if invalid
# mutate the file after preview, then apply the mutated bytes with TOKEN: expected failure
printf '%s' '{"schema":1,"app":"orders","version":2,"title":"Orders v2"}' > "$FIXTURE"/orders-v1-copy.json
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/orders-v1-copy.json "$TOKEN"
# expected: failure (exact bytes no longer match preview)
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/orders-v1.json "$TOKEN"
# expected: success; revision advances from 0 to 1
formalys "$DB" "$INSTANCE" "$URL" alice access orders
# expected: stdout includes effective role and revision 1
```

Add cases: apply with another app in the argument, apply after another successful
apply changed the revision, and rollback with stale `EXPECTED_REV`. Audit must show
the rejected apply and successful apply.

**Coverage and gaps.** Covered: preview/apply/rollback, optimistic revision check,
exact-byte binding, admin/access visibility. From 0.16 the Designer covers compatible field evolution while records exist (rename a field, make a required field optional, append choice options and optional fields); incompatible changes are refused with 409. Gaps: no arbitrary artifact authoring, no layers or models,
no canonical preview diffs, no schema sync/orphan purge, no UI, no change-set
history beyond Formalys audit requirements, no model reload behavior.

### 3. UI

**EmuFramework evidence.** Vue client routes cover login/setup, app-scoped
lists/forms, Designer, AI proposals, report designer, system maintenance,
app-data management, Apps & Models, fonts, SMTP, table browser, reports and
security users (`packages/client/src/router.ts:27-77`). Form creation uses
`POST /api/data/:table/drafts` (`packages/client/src/views/FormPage.vue:68`);
list export/import calls are in `packages/client/src/views/ListPage.vue:145-146`;
the Designer package import/rollback UI is in
`packages/client/src/views/designer/DesignerPage.vue:143-184`; AI proposal
approval confirmation is in `views/designer/AiProposalsPage.vue:44-46`.

**Formalys expected behavior.** There is no browser UI or HTTP server in the
contract. Output is a strict CLI contract: normal replies stdout, errors stderr
with failure exit, and **always** show `DEV`, instance and domain on stderr
(`CONTRACT.md:15`). The identity is synthetic: actors are simulated, never
authenticated (`src/lib.rs:1`). `auditor audit` must emit one JSON object per line.

**Synthetic fixture.**

```sh
# Normal reply: stdout is machine-parseable (access); stderr carries DEV/dev1/dev1.formalys.test context.
formalys "$DB" "$INSTANCE" "$URL" alice access orders > "$FIXTURE"/access.out 2> "$FIXTURE"/access.err
# Error path: unknown actor/app or bad command -> nonzero exit, stdout empty, stderr has DEV context.
formalys "$DB" "$INSTANCE" "$URL" mallory access orders > "$FIXTURE"/deny.out 2> "$FIXTURE"/deny.err
# Assert deny.out is empty and deny.err contains DEV, dev1, dev1.formalys.test; assert no token/package body/path.
```

**Coverage and gaps.** Covered: CLI stdout/stderr separation and context line. From 0.11, the sortable
record list and the sortable record report are covered for synthetic records.
Gaps: no login/session/UI, no forms/lists/grids/dialogs, no browser redirects or
client-side localization.

### 4. Data lifecycle and import variants

**EmuFramework evidence.** `DataContext` enforces CRUD permissions, mandatory/
type/reference validation, lifecycle hooks/events, transactions and encryption on
every read/write (`packages/core/src/data/context.ts:34-280`; synchronous hook
guards in `packages/core/src/data/hooks.ts:17-25`; lifecycle events in
`events.ts:8-89`). Record drafts run `initValue` in a transaction, store encrypted
snapshots in `FW_RecordDraft` with 24h expiry and metadata-revision checks, and
repeated save returns the already inserted record (`packages/server/src/recordDrafts.ts:12-48`,
`docs/record-lifecycle-and-images.md`). Table import/export supports CSV and XLSX,
preview mapping, insert/upsert modes, encrypted-field exclusion from search/keys,
and per-row failures (`importExport.ts:145-313`); the list UI supports an import
dialog and export (`ListPage.vue:145-146`, `ImportDialog.vue`). Data Entities use
`Header` plus line sheets in XLSX or manifest+CSV ZIP, reject legacy `.xls`, stage
previews as jobs, commit atomically per document, and return an error CSV
(`dataEntities.ts:48-120,166-234`; test `dataEntitiesArchive.test.ts`). App-level
data packages `.emuappdata` validate manifest/schema/checksums/references and
replace all app data with typed confirmation (`appDataManagement.ts:67-235,253-315`).
Archive eligibility, payload checksums, atomic catalog/restore and undo recovery
are in `archive.ts:45-284`.

**Formalys expected behavior.** 0.1.0 has **no business records or imports**.
The only persisted state is the deployment database bound to DEV, instance and URL
at init (`CONTRACT.md:5`), plus deployment/revision history and the audit log.
`init` is new-DB-only; rejected commands must still be represented in audit
(`CONTRACT.md:7,14,15`). Version numbers only move forward, even after rollback
(`CONTRACT.md:15`).

**Synthetic fixture.**

```sh
# Fresh DB rejects a second init and preserves existing state.
formalys "$DB" "$INSTANCE" "$URL" operator init system
sha256sum "$DB" > "$FIXTURE"/db.sha
formalys "$DB" "$INSTANCE" "$URL" operator init system   # expected failure; DB bytes unchanged
# Reopen after a rejection: audit still contains the rejected command as one JSON object.
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/missing.json
formalys "$DB" "$INSTANCE" "$URL" auditor audit orders
# expected: each stdout line parses as JSON; includes rejected preview; no file path logged
```

Add a case where a package file exceeds 16384 bytes or has invalid JSON and ensure
failure is rejected without changing deployed revision.

**Coverage and gaps.** Covered: DB persistence, new-DB-only init, deployment/version
history, audit of rejections, no CLI file import variants. From 0.14, CSV record
import (`POST /api/import-csv`) with two-step preview and atomic append-only
apply is covered in the web sandbox for synthetic records (up to 100 rows and
24,000 bytes, optional leading `ID` column, reference checks against existing
same-app records, and value-free audit). Gaps: no CLI tables/fields, no record
drafts or attachments, no upsert/replace CSV mode, no XLSX, Data Entity ZIP,
app-data replace or archive imports, and no data migration from EmuFramework.

### 5. Permissions

**EmuFramework evidence.** `SecurityPolicy` exposes table CRUD, forms, functions,
reports, views/charts, privileges and optional row scope
(`packages/core/src/security/policy.ts:1-23`); `buildRolePolicy` resolves
Role→Duty→Privilege and denies by default (`policy.ts:38-78`). HTTP sessions use
scrypt password hashes, session TTL, lockout/throttling and equalized timing
(`packages/server/src/auth.ts:1-247`). App visibility/customize flags filter
metadata and Designer scope (`server.ts:539-580,823-981,992-1021`). User admin
validates roles/apps, prevents removing the last enabled system admin, and
requires admin for security endpoints (`userSecurity.ts:69-120,151-251`).
Executable metadata changes require `FW_SystemAdminRole`
(`executableGuard.ts:1-92`; test `executableAdmin.test.ts`).

**Formalys expected behavior.** Four identities are fixed: reserved simulated
`operator`, `deployer`, `auditor`, and app roles `ADMIN`/member (`CONTRACT.md:7-15`).
`operator create APP ADMIN` creates the app with first revision 0 and an admin
member; `ADMIN grant APP USER` grants membership (app member only, never self);
`ADMIN` or an app member may `access APP` and sees **own effective role and
revision**; all other actors/commands are rejected and audited. No authentication
exists; actor names are checked by the store, not proven cryptographically.

**Synthetic fixture.**

```sh
formalys "$DB" "$INSTANCE" "$URL" operator create orders alice
formalys "$DB" "$INSTANCE" "$URL" alice grant orders bob      # member/alice grants bob (not self)
formalys "$DB" "$INSTANCE" "$URL" bob access orders          # own effective role + revision
formalys "$DB" "$INSTANCE" "$URL" alice grant orders alice   # expected: rejected (never self)
formalys "$DB" "$INSTANCE" "$URL" mallory grant orders bob   # expected: rejected (not ADMIN)
formalys "$DB" "$INSTANCE" "$URL" bob grant orders carol     # expected: rejected (not ADMIN)
formalys "$DB" "$INSTANCE" "$URL" deployer access orders     # expected: rejected (reserved actor)
```

Also test: grant to an app that does not exist or by a non-member; `access` for an
app where actor has no membership; `operator`/`deployer`/`auditor` using forbidden
commands. Confirm each rejection is in `auditor audit orders`.

**Coverage and gaps.** Covered: fixed simulated roles, app-local admin, no
self-grant, own effective role/revision access, reserved identities. From 0.15,
the web sandbox covers DEV app-admin viewer lifecycle for synthetic apps through
`POST /api/members/manage`: create a viewer with a one-time issued key, rotate a
viewer key with immediate session invalidation, and remove a viewer (plus the
existing grant/revoke editor flow on `POST /api/members`), with key-free audit.
Gaps: no password/session auth on the CLI, no role/duty/privilege metadata, no
row-level scope, no separate designer/customize or executable-admin grant, no
designer or app-admin web CRUD beyond the fixed viewer lifecycle, and no EMU-style
user administration API.

### 6. Encryption

**EmuFramework evidence.** `FieldEncryption` is shared AES-256-GCM (`v1` envelope
`version:iv:tag:ciphertext`) with key loaded from `EMU_SECRET_KEY_PATH` or a
mode-0600 `.emu-secret.key` beside the DB (`packages/core/src/security/fieldEncryption.ts:1-57`).
Encrypted fields are validated (string only, no default/title/index/lookup/filter/
report use): `metadata/registry.ts:558-680,794-830`; values encrypt on storage and
decrypt on trusted read (`data/context.ts:254,270-278`; `kernel.ts:770-779`);
generic APIs expose `ENCRYPTED_FIELD_MASK` (`metadata/types.ts:18,52-53`,
`server.ts:120-123,627-643`), exports blank encrypted columns and imports reject
encrypted keys (`importExport.ts:19,47-53,228-233,270`), drafts are encrypted
(`recordDrafts.ts:18-43`), SMTP password encryption is at
`integrationServices.ts:242-254`. Backup docs warn that the separate key must be
preserved; packages do not transfer trusted keys (`docs/deployment-and-isv-licenses.md:18,24-30`).

**Formalys expected behavior.** No encrypted package fields, key file, or key
management command exists in the contract. The contract’s only secret-handling
rule is explicit: **never log file paths, tokens or package bodies**
(`CONTRACT.md:19`), and normal output must keep preview token to the sole stdout
line (`CONTRACT.md:11`). Audit must record rejected commands without echoing the
token, package JSON contents, or absolute FILE path (`CONTRACT.md:14,19`).

**Synthetic fixture.**

```sh
TOKEN=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/orders-v1.json)
BOGUS=not-a-real-token
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/orders-v1.json "$BOGUS" 2> "$FIXTURE"/apply.err
# Assert: apply.err does not contain BOGUS, /tmp/formalys-fixture, or package body/title.
formalys "$DB" "$INSTANCE" "$URL" auditor audit orders > "$FIXTURE"/audit.jsonl
# Assert: every line valid JSON; none contains TOKEN/BOGUS, FILE path, or raw package JSON.
```

**Coverage and gaps.** Covered from contract: secret redaction in logs/audit and
token-free stderr/stdout discipline. Gaps: no at-rest DB encryption, no field
encryption masks/constraints, no key rotation/recovery, no encrypted backups or
drafts. Do not claim encryption parity from local SQLite alone.

### 7. Scripts

**EmuFramework evidence.** `script` artifacts are run via `new Function` with full
server process privileges (explicitly **not a sandbox**) in deterministic layer/
name order with `scriptExtension` chaining (`packages/core/src/kernel.ts:82-109,671-693`).
`function` artifacts compile transactional or async handlers, support
`functionExtension` `next()` exactly once, and receive `(ctx,args,kernel,services)`
(`kernel.ts:695-747`). Lifecycle hooks/events must be synchronous; async handlers
are rejected at registration or result time (`data/hooks.ts:17-25`,
`data/events.ts:52-60`). Only `FW_SystemAdminRole` may create/change/delete
executable artifacts (`executableGuard.ts:1-92`), verified by tests in
`packages/server/test/executableAdmin.test.ts`. HTTP/SMTP function services are
wired at `server.ts:1044-1056` and `integrationServices.ts:283`.

**Formalys expected behavior.** No script, function, lifecycle hook, or trigger
exists in 0.1.0. Package schema is exact JSON with only `schema, app, version,
title` (`CONTRACT.md:15`), so fields such as `script`, `code`, `function`,
`executionMode`, or `hooks` must be rejected rather than stored/executed. Applying
a package must have no external side effects.

**Synthetic fixture.**

```sh
printf '%s' '{"schema":1,"app":"orders","version":1,"title":"Orders","script":"kernel.actions"}' > "$FIXTURE"/bad-script.json
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/bad-script.json
# expected: non-zero exit, rejection audited; no script executed, no outside file/network effect
printf '%s' '{"schema":1,"app":"orders","version":1,"title":"Orders","code":"return 1"}' > "$FIXTURE"/bad-code.json
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/bad-code.json
# expected: rejected for exact-schema reason
```

**Coverage and gaps.** Covered: exact-schema rejection prevents executable
payloads. Gaps: no scripts/functions/hooks/events, no admin-only executable rule
(no executables), no async function services, no scheduling/triggers.

### 8. Jobs

**EmuFramework evidence.** Archive policies run via an hourly `setInterval`
(`packages/server/src/archive.ts:186-207`), due calculation supports daily/weekly
with timezone (`archive.ts:71-83`), each run writes `FW_DataJob` rows
(`archive.ts:87,216,230-237`) with running entities guarded against overlap, and
startup marks interrupted archive jobs failed (`archive.ts:190`). Staged
Data-Entity imports are jobs with 24h expiry, per-user error-file access, and
hourly cleanup (`dataEntities.ts:131-169,198-234`; test
`packages/server/test/archiveSchedule.test.ts`). Async function actions are await
outside the transactional wrapper (`server.ts:1044-1056`); update and restore are
stateful background jobs with phases/rollback/recovery (`systemMaintenance.ts:45-72,299-305,347-431`,
`updater.ts:297-495`).

**Formalys expected behavior.** There is no queue, scheduler, background thread,
retry, or job status command in the contract. Every CLI invocation is synchronous
and returns a stdout reply or stderr failure (`CONTRACT.md:6-15`). A preview token
and deployment/audit state persist in the DB; a new process invocation sees only
committed state. No “pending” or “running” states should exist.

**Synthetic fixture.**

```sh
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/orders-v1.json > "$FIXTURE"/t1
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/orders-v1.json "$(cat "$FIXTURE"/t1)"
# process exits; reopen DB in separate invocation:
formalys "$DB" "$INSTANCE" "$URL" alice access orders
# expected: revision 1 immediately, no job-wait command needed
formalys "$DB" "$INSTANCE" "$URL" auditor audit orders
# expected: audit includes preview/apply in order; no background job status
```

Also run the same commands with the process killed after output (e.g. via a wrapper
that terminates after child exit) and reopen: only completed deployment/audit is
present, and a failed/rejected invocation is fully failed (no stuck “running”).
No contract-specific kill semantics beyond last committed state should be asserted.

**Coverage and gaps.** Covered: synchronous command model and persistent result.
Gaps: no background jobs/schedulers/cleanup, no idempotency keys/retry queue, no
archive/import jobs, no update/restore recovery phases.

### 9. Reports

**EmuFramework evidence.** Report metadata includes layout/bands/tablix/parameters
(`packages/core/src/metadata/types.ts:440-573`), validated by
`validateReportLayout` (`metadata/registry.ts:807-831`). PDF route enforces
permission, declared parameters, preflight, and a 1,000-row cap plus truncation
notice/header (`packages/server/src/reports.ts:20,453-507`). Views/charts enforce
view/table permissions and CSV export cap (`packages/server/src/views.ts:234-437`;
`views.ts:403-437` for service tokens). Client report designer/launcher pages are
`packages/client/src/views/report-designer/ReportEditPage.vue` and
`views/ReportLaunchPage.vue`.

**Formalys expected behavior.** No report, PDF, view, chart, export, or report
parameter exists in 0.1.0. The only line-oriented structured output is `auditor
audit APP`, which prints one JSON object per line including rejected commands
(`CONTRACT.md:14`). All other normal replies are stdout text/JSON defined by the
implementation and errors go to stderr with non-zero exit (`CONTRACT.md:15`).

**Synthetic fixture.**

```sh
formalys "$DB" "$INSTANCE" "$URL" auditor audit orders > "$FIXTURE"/audit-report.jsonl
# expected: each line parses with jq -c .; count >= number of commands for orders
# includes both successful and rejected commands; no summary wrapper array
formalys "$DB" "$INSTANCE" "$URL" report orders 2> "$FIXTURE"/unknown.err
# expected: non-zero exit (unsupported command), stderr DEV context; no PDF/report file
```

**Coverage and gaps.** Covered: audit JSON-lines contract and rejection visibility.
From 0.9, CSV export of the record report (`GET /api/report.csv`) is covered
for synthetic records: same search and limits as the JSON report, refusals
without partial files, and the formula guard.
From 0.10, the summary charts of the record report (`GET /api/report/summary`)
are covered for choice and checkbox fields of synthetic records.
From 0.12, the drill-down value filter (`field` with `value` or `blank` on the
record endpoints, and the summary filter in the report) is covered for choice
and checkbox fields of synthetic records.
From 0.13, saved views (`GET /api/views` and `POST /api/views`) are covered for
synthetic records: a stored search, sort and value filter per app, DEV-designer
writes, and the valid flag that marks a view as needing update.
Gaps: no reports/PDF/layout/parameters, no row caps on those, no view designer
or saved column layouts, no charts other than the 0.10 summary bars for choice
and checkbox fields, no CSV export of other data, no validation report, no
report designer.

### 10. Licensing

**EmuFramework evidence.** Offline ISV licensing uses Ed25519 signatures over
sorted JSON payload bytes (`packages/core/src/licensing.ts:5-13`). Identity is
generated once in `FW_LicenseIdentity`; customer registration is immutable once
set; vendor public key trust is immutable (no replacement/rotation); license install
validates payload, signature, customer/installation/app/model/vendor, dates,
expiry, strictly increasing sequence, and renewals already valid; audit records
trust/install/status (`licensing.ts:16-66`). Status can be `missing`, `invalid`,
`not-yet-valid`, `expired`, `expiring`, `active` with 30-day warning
(`licensing.ts:68-86`); blocked apps propagate transitively to dependents
(`licensing.ts:87-91`), and writes are guarded server-side including guard capture
in scripts/hooks/actions (`kernel.ts:179-190`, tests `core/test/licensing.test.ts`).
Seller keygen/issue CLI and read-only expiry behavior are documented in
`docs/deployment-and-isv-licenses.md:26-68`; admin inventory/license endpoints are
`packages/server/src/appModels.ts:1-34`. Packages do not transfer identity, keys
or licenses (`docs/deployment-and-isv-licenses.md:18,30`).

**Formalys expected behavior.** No license concept, license file, read-only mode,
installation ID, or expiry exists in 0.1.0. The only related invariants are:
package `version` is a positive integer up to `2147483647`; versions strictly
increase even after rollback; rollback goes one step to previous deployed artifact
under a new revision; app identifiers and title are validated (`CONTRACT.md:13,15`).
Do not simulate license blocks; all valid commands work without external files.

**Synthetic fixture.**

```sh
printf '%s' '{"schema":1,"app":"orders","version":1,"title":"Orders v1"}' > "$FIXTURE"/v1.json
printf '%s' '{"schema":1,"app":"orders","version":2,"title":"Orders v2"}' > "$FIXTURE"/v2.json
T1=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/v1.json)
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/v1.json "$T1"   # rev 1
T2=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/v2.json)
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/v2.json "$T2"   # rev 2
formalys "$DB" "$INSTANCE" "$URL" deployer rollback orders 2                                   # new rev 3, artifact v1
# version monotonicity: applying v1 again must fail even though rollback restored its artifact
T3=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/v1.json)
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/v1.json "$T3"    # expected failure
```

Boundary fixtures: version `0`, `-1`, `2147483648`, non-integer/string reject;
`2147483647` accepted if no other limit; title empty, 81 chars, control char, and
leading/trailing whitespace reject; valid 1–80 trimmed title accepted.
`EXPECTED_REV` mismatch must fail without changing deployed revision.

**Coverage and gaps.** Covered: version validation/monotonicity and rollback-new-
revision semantics. Gaps: no signature trust, installation identity, expiry/warning,
read-only enforcement, renewal sequence, or license audit.

### 11. Approvals

**EmuFramework evidence.** Designer change-set apply requires
`confirmation:true` and a preview token that is actor-bound, expires in 10 minutes,
max 3 per actor, and is single-use; stale base revision returns 409 and high-risk
diff requires `confirmHighRisk` (`packages/server/src/designer.ts:162-190,628-672`;
capabilities `humanConfirmationRequired:true` at `designer.ts:433-446`). AI API
tokens are hashed, scoped `inspect/validate/propose`, app-limited, expiring/
revocable; proposals are stored `pending` and only a designer with scope over every
affected app may approve/reject; executable changes require framework admin and
are revalidated at approval (`packages/server/src/aiApi.ts:85-215`; tests
`packages/server/test/aiApi.test.ts`). Restore requires a preview token plus typed
`RESTORE`; preview is actor-bound and expires in 10 minutes
(`systemMaintenance.ts:392-431`). App data replace/delete requires typing the app
name (`appDataManagement.ts:277-312`).

**Formalys expected behavior.** `deployer preview`/`apply` is a two-step gate, but
much simpler: preview prints an opaque token as the only stdout line; apply must
recheck exact bytes, app and revision; token cannot be used for another app, bytes,
or stale revision (`CONTRACT.md:11-12`). There is no AI API, TTL, approval UI,
high-risk flag, or typed confirmation phrase; `deployer` is a reserved simulated
identity (`CONTRACT.md:15`). `ADMIN`/member separation governs app actions, not
metadata change approval.

**Synthetic fixture.**

```sh
TOKEN=$(formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/orders-v1.json)
# wrong actor
formalys "$DB" "$INSTANCE" "$URL" alice apply orders "$FIXTURE"/orders-v1.json "$TOKEN"   # reject
# wrong app
formalys "$DB" "$INSTANCE" "$URL" deployer apply billing "$FIXTURE"/orders-v1.json "$TOKEN" # reject
# wrong bytes
printf ' ' >> "$FIXTURE"/orders-v1.json
formalys "$DB" "$INSTANCE" "$URL" deployer apply orders "$FIXTURE"/orders-v1.json "$TOKEN"   # reject
# restore exact original bytes and apply succeeds
# reuse same token after successful apply (revision changed): reject
```

Audit must include each rejection and success. Assert stdout of preview is exactly
one line (the token), and no token appears in audit/stderr.

**Coverage and gaps.** Covered: explicit preview/apply gate, exact-byte and
revision recheck, actor/app binding implied by the command contract. Gaps: no AI
tokens/proposals/inbox, no preview expiry/limit, no separate high-risk confirmation,
no typed restore/replace confirmations, no multi-user approval roles.

### 12. Deployment

**EmuFramework evidence.** Production server refuses non-Docker deployments and
requires `/data/` DB paths (`packages/server/src/main.ts:13-17`); Dockerfile builds
Node/pnpm, exposes 3399, uses `/data`, `/files`, `/archive` volumes and HTTP
healthcheck; `docker-compose.yml` wires app, updater, and read-only Docker socket
proxy with `EMU_UPDATER_TOKEN` and network separation. Selected-model deployment
packs are checksum-protected JSON with schema/scope validation
(`metadataPackage.ts:8-53`), cannot move artifacts between models or overwrite
file-based artifacts (`designer.ts:495-500,553-610`), and failed applies roll back
runtime/storage (`kernel.ts:152-175`, test `deploymentV130.test.ts`). Updater pulls
image, snapshots persistent storage, switches container, checks health, and rolls
back on failure (`updater.ts:297-363`; `updaterState.ts:10-100`). Version-2 model
packages preserve unselected models and reject vendor DEV/CUS selection
(`docs/deployment-and-isv-licenses.md:7-22`).

**Formalys expected behavior.** Deployment is a local CLI operation against one
DB file; no container, network, model promotion, or updater. Package validation is
strict: JSON object with exactly integer `schema:1`, identifier `app` matching the
argument, positive integer `version` ≤ `2147483647`, `title` 1–80 trimmed
non-control chars, max 16384 bytes (`CONTRACT.md:5,15`). `deployer preview/apply/
rollback` implement the deployment state machine, and versions increase strictly
even after rollback; there must be no external side effects.

**Synthetic fixture.**

```sh
# Boundary matrix generated into a temp dir, each previewed independently:
# - exact 16384-byte valid package -> accepted; 16385 bytes -> rejected
# - title lengths 1 and 80 -> accepted; 0 and 81 -> rejected; whitespace-padded/control -> rejected
# - version 1 and 2147483647 -> accepted (within range); 0 and 2147483648 -> rejected
# - schema 1 -> accepted; 0, 2, 1.0, "1" -> rejected; extra/missing key -> rejected
# - app mismatch between CLI arg and JSON -> rejected; invalid app id -> rejected
# - malformed HTTPS_URL cases: http://, uppercase host, port, credentials, path, non-.test TLD -> rejected
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/too-big.json   # reject
formalys "$DB" "$INSTANCE" "$URL" deployer preview orders "$FIXTURE"/max-version.json # accept
# No external side effects: execute with network unavailable/resolvable host irrelevant;
# compare filesystem outside DB before/after; only DB file may change; stdout/stderr redacted.
```

**Coverage and gaps.** Covered: package schema/limits, URL grammar, app binding,
local apply/rollback, no external side effects. Gaps: no Docker images/compose,
updater, health checks, model layer promotion/preservation, file-based app
separation, runtime snapshot rollback.

### 13. Backup

**EmuFramework evidence.** Backup format `emuframework-backup` schema v4 supports
components `full/data/designer/fonts/files/archive`; export streams ZIP with
manifest checksums and limits 512 MB, 100k entries, 2 GB uncompressed
(`packages/server/src/systemMaintenance.ts:17-23,175-275,308-431`, `zipLimits.ts`).
Restore requires preview token (10 min, actor-bound) and typed `RESTORE`; Docker
deployment coordinates with updater which snapshots selected components, restores,
and rolls back on failure (`systemMaintenance.ts:279-305,392-431`,
`updater.ts:364-470`). Legacy backups remain importable
(`packages/server/test/legacyBackup.test.ts`). Separate app-data export/import
replace (`appDataManagement.ts:67-235`) and per-entity archive/restore
(`archive.ts:121-284`; tests `archiveAtomicity.test.ts`, `dataEntitiesArchive.test.ts`)
provide data-level backup/retention.

**Formalys expected behavior.** No backup, restore, export, or import-data command
exists (`CONTRACT.md:6-15`). The DB file passed as `DB` is the complete persistent
state; `operator init system` works only on a **new DB** (`CONTRACT.md:7`), so it
must refuse to overwrite/truncate an existing database. Audit is queryable via
`auditor audit APP` and must survive reopen.

**Synthetic fixture.**

```sh
# Existing DB integrity: init must fail without changing bytes.
sha256sum "$DB" > "$FIXTURE"/before.sha
formalys "$DB" "$INSTANCE" "$URL" operator init system 2> "$FIXTURE"/reinit.err
# expected: non-zero exit; sha256 matches before.sha; db remains readable
# Persistence across restart: deploy v1, reopen process, check access revision and audit.
formalys "$DB" "$INSTANCE" "$URL" alice access orders
formalys "$DB" "$INSTANCE" "$URL" auditor audit orders
# Test clean restore only by copying the DB file manually to a fresh path and reopening:
cp "$DB" "$FIXTURE"/copy.db
formalys "$FIXTURE"/copy.db "$INSTANCE" "$URL" alice access orders
```

Also test empty/missing parent directory creation for new DB if implementation
supports it, and ensure failed `init`/`preview` leaves no partial/foreign artifact
files outside DB.

**Coverage and gaps.** Covered: local DB persistence, new-DB-only init, audit
availability after reopen. Gaps: no backup archive/manifest/checksums/limits, no
restore preview/typed confirmation/rollback, no component-level backup, no
app-data replace or archive/restore commands.

### 14. Integrations

**EmuFramework evidence.** Function runtime services expose guarded HTTP and SMTP
(`packages/server/src/integrationServices.ts:283`). HTTP resolves host once and
connects to pinned public address, blocks private/loopback/link-local addresses,
supports bounded redirects, response cap 5 MB, message cap 1 MB, recipient cap 50,
and timeouts (`integrationServices.ts:11-18,106-219`; tests
`ssrfGuard145.test.ts`, `integrations.test.ts`). SMTP settings store password
encrypted, expose `publicSettings` without secret, and support save/verify/test
(`integrationServices.ts:226-301`; client `SmtpSettingsPage.vue`). AI API tokens
and human proposals (`aiApi.ts`), View service tokens scoped to views
(`views.ts:403-437`), and updater communication via Docker socket proxy
(`docker-compose.yml`, `updater.ts:36-104`) are the other external interfaces.
The docs warn scripts/HTTP/email external effects cannot be rolled back with
SQLite (`docs/deployment-and-isv-licenses.md:16`).

**Formalys expected behavior.** `No external side effects` (`CONTRACT.md:15`).
The CLI makes no network connections, sends no email, calls no AI/updater service,
and does not treat `HTTPS_URL` as a live endpoint. `HTTPS_URL` is purely a
validated identifier: `https://` plus lowercase ASCII DNS labels ending in `.test`,
without port, credentials, slash, or path (`CONTRACT.md:5`). Simulated actor
identities (`operator`, `deployer`, `auditor`) are not external integrations.

**Synthetic fixture.**

```sh
# URL grammar cases accepted: https://dev.formalys.test, https://a.b.dev1.test
# rejected: http://dev.formalys.test, https://DEV.formalys.test, https://dev.formalys.test:443,
#           https://user:pass@dev.formalys.test, https://dev.formalys.test/path, https://dev.formalys.com,
#           https://-bad.test, https://.test
# For each case run operator init system on a NEW DB and assert success/failure without any network attempt.
formalys "$FIXTURE"/netless.db dev1 https://unresolvable.formalys.test operator init system
# expected: succeeds because no DNS/HTTP call is made; package workflow also works offline.
# Good fixture URL:
formalys "$FIXTURE"/offline.db dev1 https://dev1.formalys.test operator init system
formalys "$FIXTURE"/offline.db dev1 https://dev1.formalys.test operator create orders alice
formalys "$FIXTURE"/offline.db dev1 https://dev1.formalys.test auditor audit orders
```

**Coverage and gaps.** Covered: no external side effects, URL validation, offline
operation. Gaps: no HTTP client/SSRF rules/test hooks, no SMTP settings/verify/
test, no AI/view tokens/API, no updater integration, no integration services.

---

## Cross-cutting test priorities for Formalys 0.1.0

1. **Contract perimeter first:** exact package schema/limits/title/version, URL
   grammar, identifier grammar, actor/app/command arity, stdout/stderr separation
   with `DEV instance domain` context, exit codes, and no leak of paths/tokens/body.
2. **Authorization boundaries:** reserved actor misuse, app-membership checks,
   `ADMIN grant` non-self and app-member rule, member `access` returns only own
   role/revision, cross-app isolation.
3. **Deployment state machine:** new-DB-only init; preview→apply exact-byte/app/
   revision checks; token sole stdout; stale/bogus/reused token failures; apply
   increments revision; rollback `EXPECTED_REV`, one step to previous artifact,
   new revision; versions strictly increase after rollback.
4. **Persistence/audit:** reopen DB preserves deployments/roles/revision; dispatched
   commands including rejections appear as one JSON object per line in audit;
   audit/errors redact tokens, file paths, package bodies; failed calls leave DB
   unchanged except required audit entry; no files/network side effects.
5. **Explicit non-goals:** do not claim EmuFramework parity for layers/Designer
   UI/record imports/encryption/scripts/jobs/reports/ISV licenses/AI approvals/
   Docker deploy/backup/SMTP/HTTP. Those are out of 0.1.0 scope unless the
   contract is deliberately expanded.

## Reference test map in EmuFramework

Useful existing suites for a deeper parity comparison (all at `767906e`):
`packages/core/test/{metadata,extensions,changeSet,security,encryptedFields,licensing,lifecycle140,dataApi,webArtifacts,reportLayout}.test.ts`;
`packages/server/test/{designer,designerAbort147,designerPersistence147,metadataPackage,aiApi,appAccess,userSecurity,executableAdmin,importExport,dataEntitiesArchive,dataEntityExtension,appDataManagement,archiveAtomicity,archiveSchedule,reports,views,integrations,ssrfGuard145,systemMaintenance,backupZipLimits,deploymentV130,appDataManagement,localization*}.test.ts`;
`packages/client/test/*.test.ts`. These confirm the reference behaviors above but
were not executed as part of this read-only research.
