# Formalys 0.28.0 vs EmuFramework 1.4.8

**Summary as of December 20, 2026:** Formalys supports layered form design,
record management, CSV import, reports, inspection of the current session's
permissions, and signing out other sessions on the same account through the web.
Apps that use these features can begin trial migration with synthetic data.
Apps that need scripts, scheduled jobs, field-level encryption, SSO, AI, or ISV
licensing still face significant gaps. Formalys tests have not established that
it uses fewer resources than EMU or can fully replace the existing system.

**Decision:** Pilot a form-and-record workflow with synthetic data. Keep workloads
that depend on the gaps below on EMU until their requirements are met and tested.
A portable Formalys core does not import an EMU application.

## What changed since the CLI comparison

The [original 0.1.0 study](parity-0.1.md) describes the legacy CLI. Its restrictions
still matter when invoking that CLI. This comparison also covers the HTTPS studio,
operator tools and installation kits for Formalys `0.28.0` (tested commit `0c71512`; builds on the `0.27.0` release `b2fcea6`). The 0.28.0 change adds operator-only SSO account links (`sso-link-apply`, `sso-link-list`, `sso-link-revoke`) for mappings that pass the 0.27 preflight checks. Links are stored on web schema 10 and shown as a read-only **Corporate sign-in** row in My access. There is no SSO login yet, and live SSO remains open.
The EMU reference is the same inspected source tree at `767906e`, version 1.4.8.
The numbered sections in the original study give the corresponding EMU source
paths and test references. Neither product was benchmarked for this update.

**Partial** means a related workflow exists but differs in scope or guarantees.
**Gap** means the EMU capability has no documented equivalent in this release.
The links point to Formalys contracts or executable checks. No row asserts complete parity.

| # | Workflow | Formalys 0.27.0 | Remaining EMU requirement |
|---|---|---|---|
| 1 | Layers | **Partial** · [Versioned shared cores](shared-form-cores.md) with ISV → LOC → DEV → CUS, field provenance and label inheritance | SYS and the wider metadata extension model |
| 2 | Designer | **Partial** · [Form editing](stable-field-ids.md), stable field IDs, compatible changes with records, [history and restore](../scripts/history-smoke.py) | General metadata authoring, change sets and EMU model exchange |
| 3 | UI | **Partial** · [HTTPS studio](web.md) with Designer, Records, App Admin, read-only [My access](web.md#my-access-panel-025) and confirmed [Active sessions](web.md#active-sessions-in-my-access-026) self-service session management (`GET /api/my-sessions`, `POST /api/my-sessions/sign-out-others`; [checks](../scripts/my-sessions-smoke.py), [contract](web-contract.md#026-my-sessions)) | EMU page/component model and equivalent navigation for existing applications |
| 4 | Data lifecycle | **Partial** · [Record CRUD and transfer](records.md), JSON and [CSV preview/import](../scripts/csv-import-smoke.py) | XLSX, entity ZIPs, archive lifecycle, server-side record drafts and full app-data replacement |
| 5 | Permissions | **Partial** · [App membership and editing grants](../scripts/members-smoke.py), scoped sessions, layer editing rules, read-only [My access](../scripts/my-access-smoke.py) ([0.25 contract](web-contract.md#025-my-access)), self-service session management (`GET /api/my-sessions`, `POST /api/my-sessions/sign-out-others`; [checks](../scripts/my-sessions-smoke.py), [0.26 contract](web-contract.md#026-my-sessions)), an offline operator [`sso-preflight`](sso-preflight.md) check of planned identity mappings (read-only; no login, linking or network), and operator-only [SSO account links](sso-links.md) (`sso-link-apply`, `sso-link-list`, `sso-link-revoke`; stored only after preflight-equivalent checks, audited, with a read-only **Corporate sign-in** row in My access, and no login) | Live SSO login and IdP configuration, web management of links, Role → Duty → Privilege policy and equivalent executable administration |
| 6 | Encryption | **Gap** · [HTTPS and session controls](web-contract.md) protect access. Audit redaction limits logged content. | Field-level encryption, masking, key management and encrypted record drafts |
| 7 | Scripts | **Gap** · [Form definitions](web-contract.md) describe fields and validation | User-defined scripts, functions and lifecycle hooks |
| 8 | Jobs | **Gap** · [Operator commands](portable-cores.md) run on demand | Scheduled archive jobs, queues and background maintenance orchestration |
| 9 | Reports | **Partial** · [Browser reports and summaries](../scripts/report-smoke.py), [saved search, sort and filter views](../scripts/views-smoke.py) | PDF report designer, parameterized rendering and chart views |
| 10 | Licensing | **Gap** · [Core versions](portable-cores.md) track changes | Signed offline ISV licenses, installation binding, renewal and expiry enforcement |
| 11 | Approvals | **Partial** · [Single-use core preview/apply](../scripts/portable-cores-smoke.py) and CSV confirmation | General human approval inbox, scoped AI actions and EMU high-risk confirmation rules |
| 12 | Deployment | **Partial** · [Home and Compose kits](../deploy/home/README.md) and [Compose kit](../deploy/compose/README.md), [public access recipes](public-access.md) for a proxy, Cloudflare Tunnel profile, Tailscale Serve and Caddy with an offline origin move (0.29), several instances per server with their own origin, port, state and tunnel (0.30), portable core upgrades, impact checks and rollback | EMU model-package compatibility, updater, full application promotion, and live tunnel or public-route operation |
| 13 | Backup | **Partial** · [Stopped-instance backup verification and recovery](../scripts/test-recovery.sh) | Selective EMU backup components, archive restore and per-app data replacement |
| 14 | Integrations | **Gap** · The [web API](web-contract.md) serves scoped Formalys workflows | Outbound function HTTP and SMTP services, AI and external view tokens |

## Layer and session access workflow (0.18–0.28)

| Release | Operator, designer or user action | Evidence |
|---|---|---|
| 0.18 | Share a versioned ISV core between apps in one instance | [Shared core checks](../scripts/shared-cores-smoke.py) |
| 0.19 | Preview and apply a portable core package across instances and check rollback eligibility | [Package contract](portable-cores.md) |
| 0.20 | Inspect upgrade or rollback impact for the current app before applying | [Designer impact checks](../scripts/impact-smoke.py) |
| 0.21 | Summarize impact across apps in a DEV instance without bulk changes | [Operator checks](../scripts/impact-summary-smoke.py) |
| 0.22 | Inspect a saved field's owner, label history and option sources through the selected layer | [Provenance checks](../scripts/provenance-smoke.py) |
| 0.23 | Stage removal of a local label override, then save with permission and conflict checks | [Inheritance checks](../scripts/label-inherit-smoke.py) |
| 0.24 | Find saved label overrides in one scoped read and open Layer history without losing draft edits | [Inventory checks](../scripts/label-overrides-smoke.py) |
| 0.25 | Inspect the current session's role, effective capabilities and per-layer editing access in a read-only panel without losing draft edits | [My access checks](../scripts/my-access-smoke.py) |
| 0.26 | Inspect current session expiry and other active session count, and sign out other active sessions after explicit confirmation without rotating keys or losing draft edits | [My sessions checks](../scripts/my-sessions-smoke.py) |
| 0.27 | Offline operator `sso-preflight` check of a planned SSO mapping plan against existing accounts, with redacted output and no login, linking or database changes (SSO remains open) | [SSO preflight guide](sso-preflight.md) and [valid](../examples/sso-mapping-plan-valid.json) and [invalid](../examples/sso-mapping-plan-invalid.json) synthetic plans |
| 0.28 | Operator stores, lists and revokes SSO account links for preflight-passing mappings (all or nothing, redacted, audited) and sees a read-only Corporate sign-in state in My access; there is no SSO login yet | [SSO account links guide](sso-links.md) and [synthetic link plan](../examples/sso-link-plan.json) |

For example, if LOC explicitly repeats the ISV label **Color**, the LOC list shows
**Matches inherited**. A DEV patch that only appends a choice does not appear in
the DEV list. A CUS rename is invisible from DEV. The list is read-only. Removing
an override requires an authorized edit and a separate save.

## Evidence and migration gates

- **Verified on synthetic data at this release for 0.30.0.** The kit tests cover:
  `scripts/test-home.sh` with UAT and PROD initialized, started and checked side
  by side, each with its own origin, identity, state directory and backup, plus
  refusal of a state directory that belongs to another instance; back-compat
  with 0.29 config (no `instance=` and `env=` lines means `home` and `DEV`) and
  with state that has no config file; `scripts/test-compose.sh` with static
  package checks and a staged run of two instances (DEV and PROD proxies on
  different ports and origins, both healthy at once, separate backups); and
  `scripts/test-recovery.sh` with a backup from a non-`home` instance. Results
  for this release are in the release notes. Rust tests: see release notes.
  Open: live Docker Engine (`docker compose config`, containers and volumes),
  live Cloudflare Tunnel routes for several instances, and real-browser QA of
  the public routes.
- **Verified on synthetic data at this release for 0.29.0.** The Home kit test
  (`scripts/test-home.sh`) passed against the packaged archive, covering the
  stored config, origin mismatch refusal, proxy-mode start, health and status,
  a refused `move-origin` while running, the move itself and the refused old
  origin afterwards. [`scripts/public-origin-smoke.py`](../scripts/public-origin-smoke.py)
  passed against the packaged `formalys-web`: portless origins that need
  `--listen`, loopback-only proxy, `Host` and `Origin` refusals, `X-Forwarded-*`
  ignored, session revocation on move and the new origin. `scripts/test-recovery.sh`
  passed against the same binary. `scripts/test-compose.sh` passed its static
  package checks (checksum, layout and the nine-file set); the Compose config
  and live checks were skipped because Docker Engine is not installed. Open:
  the Rust suite (`cargo test --locked`), clippy and fmt, which were not run on
  the build machine because it has no C linker; live Docker Engine; a live
  Cloudflare Tunnel or Tailscale Serve route; real-browser QA of the public
  routes; live SSO and AI. The [public access recipes](public-access.md) are
  sandbox guidance, not production hosting.
- **Verified on synthetic data at `0c71512` for 0.28.0.** All 260 Rust tests,
  the Designer DOM suite, 21 HTTPS regression suites (including the new
  [SSO links smoke](../scripts/sso-links-smoke.py)), nine static HTTPS suites,
  offline recovery and Home installation passed, and the Home and Compose kits
  carry the byte-identical static binary. Operator SSO account links are
  documented in [SSO account links](sso-links.md), with the
  [synthetic link plan](../examples/sso-link-plan.json). Compose was packaged
  but not run because Docker Engine is not installed. Live Docker Engine,
  real-browser visual QA, live SSO login and AI remain open.
- **Verified on synthetic data at `93b6259` for 0.27.0.** All 243 Rust tests,
  the Designer DOM suite, 19 HTTPS regression suites, seven static HTTPS
  suites, offline recovery, Home installation, and staged Compose checks passed.
  The [SSO preflight smoke](../scripts/sso-preflight-smoke.py) passed on the
  native and static release binaries. The
  [SSO mapping preflight guide](sso-preflight.md) includes synthetic
  [valid](../examples/sso-mapping-plan-valid.json) and
  [invalid](../examples/sso-mapping-plan-invalid.json) plans. Live Docker
  Engine, real-browser visual QA, live SSO and AI remain open.
- **Verified on synthetic data at `58c6780` for 0.26.0.** All 222 Rust tests,
  the [Designer DOM suite](../scripts/designer-test.cjs), 19 HTTPS suites including
  [My access](../scripts/my-access-smoke.py) and [My sessions](../scripts/my-sessions-smoke.py),
  and seven static musl HTTPS suites passed. Offline recovery, Home installation,
  staged Compose configuration and entrypoint checks passed. Live Docker Engine
  and real-browser visual QA remain open. SSO and AI remain unscheduled.
  See the [release notes](../CHANGELOG.md).
- **Before migrating an app**, map each required workflow to the table, rehearse
  import and recovery on a copy, and compare record counts, stable IDs, permission
  denials and report totals. Validate its scripts and integrations separately.
- **Performance remains unverified.** Use equivalent isolated hosts and identical
  synthetic workloads. Compare idle and peak RAM, idle CPU and CPU-seconds per
  successful operation separately, including tunnel overhead. Record p95 latency,
  throughput, errors and correctness over at least three runs. A local CLI timing
  cannot establish web workload parity.
- **Coexistence remains unverified.** The 8 GB / 4-core target is two EMU plus
  two Formalys instances. Validate on an isolated replica before any live rollout.
  Four Formalys instances alone cannot establish that existing EMU users are unaffected.

## Keeping this comparison current

For each release, compare the [changelog](../CHANGELOG.md) against all 14 rows,
update changed workflows and linked checks, and record the tested commit and
untested boundaries. When the EMU baseline changes, recheck its source references
before carrying forward any gap. Keep historical CLI fixtures in the original study.
