# SSO mapping preflight (0.27, F-001 phase 1; link checks 0.28)

`formalys-web sso-preflight` is an **offline, operator-only, strictly read-only**
check. An operator gives it a planned list of external identity mappings and an
existing Formalys web database. It reports which planned rows could be linked
and which would fail. It never links an account, never logs anyone in and
never changes the database. Use it only with synthetic data in this release.

From 0.28 the operator can store links for rows that pass this check. See
[SSO account links](sso-links.md). Preflight itself still writes nothing.

```text
formalys-web sso-preflight DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json
```

A runnable synthetic plan is in
[`examples/sso-mapping-plan-valid.json`](../examples/sso-mapping-plan-valid.json),
and a plan that fails on purpose is in
[`examples/sso-mapping-plan-invalid.json`](../examples/sso-mapping-plan-invalid.json).

## Explicit limits

Phase 1 is deliberately narrow. It does **not**:

- use the network: it runs entirely on local files and makes **no network calls**;
- change login: no SSO login, callback, cookie or session behaviour is added or changed;
- link accounts: a `ready` row does not create, bind or rename anything;
- write to the database: no writes, no migrations, no `events` audit rows and no SQLite sidecar files;
- verify the identity provider: it makes **no claim** that an issuer is real, trusted, reachable, or that a subject exists there. There is no OIDC discovery, token validation or JWKS check;
- change the UI: the browser studio is unchanged;
- migrate the schema: it accepts web database **schema 9 or 10** and never runs
  a migration. Schema 10 (0.28) adds the `sso_links` table; on schema 9 the two link
  checks (12 and 13) are skipped.

Full live SSO remains an open EMU requirement. See
[parity row 5](parity.md).

## Mapping plan input (`formalys.sso-mapping-plan.v1`)

The plan is a single JSON object on **stdin**.

```json
{
  "format": "formalys.sso-mapping-plan.v1",
  "mappings": [
    {
      "issuer": "https://idp.example.test",
      "subject": "opaque-subject-0001",
      "user": "alice",
      "app": "inventory",
      "expected_role": "designer"
    }
  ]
}
```

### Bounds

- Maximum size: **256 KiB** (`256 * 1024` bytes). Stdin is read up to one byte past
  the limit.
- `mappings` must have **1 to 1000** rows.
- Empty stdin, excessive input and an out-of-range row count each exit `1` with
  a fixed error message.

### Strict parsing

The parser is a custom streaming visitor, not a generic JSON map. It rejects:

- a non-object root, or any non-object row;
- duplicate keys at the top level or inside any row;
- unknown fields at the top level or inside any row, so tokens, emails, notes or
  extra fields cannot be smuggled in;
- missing required fields, or a number, boolean or `null` where a string is required;
- any non-whitespace bytes after the root object.

Every structural rejection is an exit `1` with a static redacted message.

### Top-level fields

| Field | Rule |
|---|---|
| `format` | Required string, exactly `formalys.sso-mapping-plan.v1` |
| `mappings` | Required array of 1 to 1000 row objects |

### Row fields

Every row has exactly these five required string fields.

| Field | Rule |
|---|---|
| `issuer` | `https://` host, optional `:port` and path. 1 to 256 bytes, printable ASCII only (`0x21`–`0x7e`). Lowercase `https://` scheme. Host labels have 1 to 63 ASCII letters, digits, or hyphens, and start and end with a letter or digit. Optional decimal port `1`–`65535` with no leading zeros. No `?`, `#`, `@` or `\`. Compared **verbatim**, case-sensitive, never normalized. |
| `subject` | Opaque external subject identifier. 1 to 256 bytes. No leading or trailing whitespace and no control characters. Compared **verbatim**, case-sensitive. |
| `user` | Formalys username. Must pass the same `validate_identifier` rule as the CLI (`[a-z][a-z0-9_-]{0,47}`). |
| `app` | Formalys app identifier. Must pass `validate_identifier` and must not be `system`. |
| `expected_role` | Exactly one of `designer`, `viewer`, `editor` or `app-admin`. |

There is **no** auto-matching. The tool does not guess from email or display
name, does not case-fold, and does not normalize issuers or subjects.

### Exact role definitions

`expected_role` is compared with the role Formalys already computes for the
existing account (the same logic as `Capabilities::for_session`):

| Existing account | Effective role |
|---|---|
| `app_admin = true` | `app-admin` |
| not app admin, role `designer` | `designer` |
| not app admin, role `viewer`, `editor = true` | `editor` |
| not app admin, role `viewer`, `editor = false` | `viewer` |

A `viewer` row with `expected_role` `editor` only matches an account that already
holds the delegated editor grant. The tool never grants or revokes it.

## Issue codes

Each row is evaluated independently, in input order. It collects every
applicable issue in the fixed order below. Each code is a stable identifier
that appears in the report. Codes 12 and 13 are evaluated only on schema 10.

| # | Code | Meaning |
|---|---|---|
| 1 | `invalid_issuer` | `issuer` is not a valid https URL under the rule above. |
| 2 | `invalid_subject` | `subject` is not an opaque 1–256 character value without control characters or outer whitespace. |
| 3 | `invalid_user` | `user` is not a valid Formalys identifier. |
| 4 | `invalid_app` | `app` is not a valid Formalys app identifier. |
| 5 | `invalid_expected_role` | `expected_role` is not `designer`, `viewer`, `editor` or `app-admin`. |
| 6 | `duplicate_identity` | The exact `(issuer, subject)` pair appears on more than one row. Flagged on **every** such row. Only checked when both fields are valid. |
| 7 | `duplicate_target` | The same `user` appears on more than one row. Flagged on **every** such row. Only checked when `user` is valid. |
| 8 | `unknown_app` | `app` does not exist in this database. Only checked when `app` is valid. |
| 9 | `unknown_user` | `user` does not exist in this database. Only checked when `user` is valid. |
| 10 | `app_mismatch` | `user` exists but is bound to a different app. The report does not name that app. |
| 11 | `role_mismatch` | `user` exists on the same app, and the effective role is not `expected_role`. Skipped when `app_mismatch` fires, so the report never reveals a role on another app. |
| 12 | `identity_linked_elsewhere` | Schema 10 only. The exact `(issuer, subject)` already has a link to a **different** `user`. Only checked when `issuer` and `subject` are valid. |
| 13 | `user_already_linked` | Schema 10 only. `user` already has a link with a **different** issuer or subject. Only checked when `user` is valid and exists. An identical link (same user, issuer and subject) is not an issue. |

A row is `ready` when it has no issues and `failed` otherwise. Issue counts in
the report are totals across all rows.

## Redacted JSON report (`formalys.sso-preflight-report.v1`)

On success or row failures, the full report is printed to **stdout**. The
report never contains a raw `issuer`, `subject`, `user`, `app`, `expected_role`,
input snippet, token, key, digest, session ID or database content. Rows are
identified only by their zero-based index.

```json
{
  "ok": true,
  "format": "formalys.sso-preflight-report.v1",
  "read_only": true,
  "instance": "demo",
  "env": "DEV",
  "rows_total": 2,
  "counts": {
    "ready": 2,
    "failed": 0
  },
  "issue_counts": {},
  "rows": [
    {
      "row": 0,
      "status": "ready",
      "issues": []
    }
  ],
  "next_step": "Read only. Preflight only checks existing accounts; no SSO login, linking or database changes were performed."
}
```

- `issue_counts` is a JSON object whose keys are sorted alphabetically and which
  lists only codes with a count above zero.
- `rows` is ordered by `row`, from `0` to `rows_total - 1`.
- `ok` is `false` when any row fails. `counts.failed` then counts failing rows.

## Exit codes and messages

| Exit | Stdout | Stderr | When |
|---|---|---|---|
| `0` | Full report | Nothing | Valid plan and every row is `ready`. |
| `1` | Full report | Static `sso preflight failed` | Valid plan with at least one `failed` row. |
| `1` | Nothing | Static redacted error | Invocation error, DB open or identity error, input bounds, or strict JSON structure error. |
| `1` | Possibly incomplete report | `could not write preflight report` | Writing the JSON to stdout failed. |

Errors never echo the plan, the database contents or any identifier.

## Read-only database guarantees

- Use a stopped database or a consistent offline backup. Keep the database
  unchanged for the duration of the check. The command accepts Formalys's
  default rollback-journal format and refuses WAL-format databases or a
  database with existing `-wal`, `-shm`, or `-journal` files.
- The database is opened with `SQLITE_OPEN_READ_ONLY` and `SQLITE_OPEN_NOFOLLOW`.
  A symlink or a non-regular file is rejected before opening.
- The connection sets `PRAGMA trusted_schema=OFF` and `PRAGMA query_only=ON`.
- The `web_identity` row must match the `INSTANCE`, `DEV|UAT|PROD` and origin
  arguments. Otherwise stderr reports `web database identity mismatch`.
- `PRAGMA user_version` must equal **9** or **10**. Otherwise the command fails with
  `unsupported web schema version`. The command **never** runs migrations.
  On schema 9 the link checks (codes 12 and 13) are skipped.
- Mapping evaluation uses one deferred read transaction that is never committed.
- The command works on a `0444` file or in a read-only directory, because it
  never creates or rewrites a file.
- Zero writes, zero migrations, zero `events` rows and zero sidecar files are created.

## Worked examples

Both example files use the synthetic issuer `https://idp.example.test`. They are
written for a sandbox database in which `inventory` exists, `alice` is a
designer, `bob` is a viewer, `erin` is a viewer with the delegated editor grant,
`admin` is an app admin, `dave` is bound to a different app, and `grace` does
not exist. The outcomes below follow from the rules above. On a schema 10
database that already holds links for these identities, codes 12 and 13 can
also appear.

**Valid plan** (`sso-mapping-plan-valid.json`): all four rows are `ready`, so the
command exits `0`.

**Invalid plan** (`sso-mapping-plan-invalid.json`): exits `1` with a failed report.

| Row | User | Issues | Why |
|---|---|---|---|
| 0 | `alice` | `duplicate_identity` | Same `(issuer, subject)` as row 1 |
| 1 | `erin` | `duplicate_identity` | Same `(issuer, subject)` as row 0 |
| 2 | `bob` | `duplicate_target` | Same `user` as row 3 |
| 3 | `bob` | `duplicate_target` | Same `user` as row 2 |
| 4 | `grace` | `unknown_user` | Not in the database |
| 5 | `dave` | `app_mismatch` | Bound to another app; the other app is not named |
| 6 | `admin` | `role_mismatch` | Effective role `app-admin`, expected `designer` |

## Open IdP questions before live SSO

Phase 1 answers only "does this planned mapping fit the existing accounts?". The
following decisions must be made before any live SSO account linking. None of
them is decided by this release.

1. **Approved issuer and tenant allowlist.** Which issuers and tenants may be
   trusted, per environment (`DEV`, `UAT`, `PROD`)? Who approves a change?
2. **Immutable subject claim.** Which claim is the stable opaque subject (for
   example a provider-issued `sub`), and never a mutable email or display name?
   How is a changed subject handled?
3. **Account lifecycle, deprovisioning and moved accounts.** What happens when
   a person leaves, is disabled at the IdP, or moves to another app? How are
   existing Formalys accounts reconciled, and who signs off on a move?
4. **Break-glass and key rotation.** Which local admin account is the break-glass
   path when SSO is down? How are its keys stored, rotated and audited, and how
   is it protected from being used as a routine login?
5. **Token and session assurance, MFA.** Which token lifetimes, session lengths
   and assurance levels (including MFA or conditional access claims) are
   required before a session is trusted? Which checks are done on each login?

Until these questions are answered in writing for each environment, keep
`sso-preflight` as a synthetic-data check only. See also
[`parity.md`](parity.md) row 5, [`web.md`](web.md#operator-cli-commands) and
[SSO account links](sso-links.md).
