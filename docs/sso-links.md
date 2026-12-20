# SSO account links (0.28, F-001 phase 2)

Formalys 0.28 lets a Framework Admin store a link between a corporate identity
and an existing Formalys account, using three operator commands:
`sso-link-apply`, `sso-link-list` and `sso-link-revoke`. A link is only stored
for a mapping that passes the 0.27 [SSO mapping preflight](sso-preflight.md)
checks, plus two link checks. Every change is audited.

**There is no SSO login in this release.** Nothing reads `sso_links` to
authenticate anyone. Sign-in still uses the Formalys access key, and the only
web change is a boolean "corporate sign-in linked" in **My access**. Use this
release with synthetic data only.

## Trust model

- The operator is a **Framework Admin with shell access** to the web database.
  This is the same trust level as `issue`, `layer-grant` and `sso-preflight`.
- There is no web API and no web screen that creates, lists or revokes links.
- Nothing is matched automatically. The operator writes each `issuer`, `subject`,
  `user` and `app` in the plan. The tool does not guess from email or display
  name, does not case-fold and does not normalise an issuer or subject.
- The tool does not verify the identity provider. It makes no network call, reads
  no IdP metadata or keys, and checks no token. A stored link means only "the
  operator says this identity belongs to this account".

## Workflow

Run the steps in this order. Preflight is read-only and can run on an offline
backup. Apply, list and revoke open the database the same way as other operator
commands, so stop the web server first:

1. **Preflight** (read-only, optional but recommended):
   `formalys-web sso-preflight DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json`
2. **Apply** (all or nothing, writes links and audit events):
   `formalys-web sso-link-apply DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json`
3. **List** (redacted, read-only):
   `formalys-web sso-link-list DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT`
4. **Revoke** one account's link:
   `formalys-web sso-link-revoke DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT USER`

All three commands open the database with the normal migrated, writable open
used by other operator commands. `ENV` is `DEV`, `UAT` or `PROD`. `INSTANCE`,
`ENV` and origin must match the database identity, as for other operator
commands.

A runnable synthetic plan is in
[`examples/sso-link-plan.json`](../examples/sso-link-plan.json). It uses the
`https://idp.example.test` issuer and the `inventory` app, and assumes the
sandbox accounts `alice` (designer) and `bob` (viewer) from the
[preflight examples](sso-preflight.md#worked-examples).

## Input (`formalys.sso-mapping-plan.v1`)

`sso-link-apply` takes exactly the format described in
[SSO mapping preflight](sso-preflight.md#mapping-plan-input-formalyssso-mapping-planv1):
one JSON object on stdin, at most **256 KiB**, with `mappings` of **1 to 1000**
rows. Each row has exactly `issuer`, `subject`, `user`, `app` and
`expected_role`. Unknown fields, duplicate keys and any structural error are
rejected with exit `1` before the database is changed. The same strict parser is
used by preflight, apply and the link checks.

## Link checks

Apply runs the full [preflight issue codes](sso-preflight.md#issue-codes) (1–11)
and two link-specific codes (12–13) inside one write transaction. The link codes
are checked only on schema 10, which is where `sso_links` exists.

| # | Code | Meaning |
|---|---|---|
| 12 | `identity_linked_elsewhere` | The exact `(issuer, subject)` is already linked to a **different** account. |
| 13 | `user_already_linked` | The target account already has a link to a **different** identity. |

A link that already exists for the same user, issuer and subject is not an
issue. It is reported as `unchanged`.

## Apply: all or nothing

- The plan is parsed and validated before the database is opened. An invalid plan
  leaves the database untouched, including its schema version (a schema 9 file
  stays at schema 9).
- If **any** row has an issue, nothing is stored. The redacted report is printed
  to stdout with `"ok": false`, stderr shows `sso link apply failed`, and the
  command exits `1`. There are no rows and no events.
- If **every** row passes, each row is stored in order:
  - an identical link (same user, issuer and subject, and the same stored app and
    role) already exists → `unchanged`, with no write and no event;
  - the same identity is linked but its stored app or role is stale → the row is
    refreshed in place (app, role and time updated) → `linked`, with one
    `sso.link` event;
  - otherwise the link is inserted → `linked`, with one `sso.link` event.
  The command commits and exits `0`.
- Stored `app` and `role` are a snapshot of the account's app and **effective**
  role at link time, using the same role rules as the web session.

### Apply report (`formalys.sso-link-report.v1`)

Success, with one new link and one unchanged link:

```json
{
  "ok": true,
  "format": "formalys.sso-link-report.v1",
  "instance": "demo",
  "env": "DEV",
  "rows_total": 2,
  "read_only": false,
  "counts": {
    "linked": 1,
    "unchanged": 1,
    "failed": 0
  },
  "issue_counts": {},
  "rows": [
    { "row": 0, "status": "linked", "issues": [] },
    { "row": 1, "status": "unchanged", "issues": [] }
  ],
  "next_step": "Links stored. SSO login is not enabled in this release."
}
```

Failure, with one row that cannot be linked (`ok` is `false`, nothing is stored):

```json
{
  "ok": false,
  "format": "formalys.sso-link-report.v1",
  "instance": "demo",
  "env": "DEV",
  "rows_total": 2,
  "read_only": false,
  "counts": {
    "linked": 0,
    "unchanged": 0,
    "failed": 1
  },
  "issue_counts": {
    "identity_linked_elsewhere": 1
  },
  "rows": [
    {
      "row": 0,
      "status": "failed",
      "issues": [
        {
          "code": "identity_linked_elsewhere",
          "message": "issuer and subject are already linked to another account"
        }
      ]
    },
    { "row": 1, "status": "ready", "issues": [] }
  ],
  "next_step": "No links were stored. Fix the failed rows and run sso-preflight again."
}
```

The report always lists every row by index. After a failed apply, a row without
issues has status `ready` (it passed but nothing was stored), and `linked` and
`unchanged` are both `0`.

The report never contains a raw `issuer`, `subject`, `user` or `app`. Rows are
identified only by their zero-based index. `issue_counts` lists only codes with
a count above zero, sorted alphabetically.

Exit codes for apply:

| Exit | Stdout | Stderr | When |
|---|---|---|---|
| `0` | Report (`ok: true`) | Nothing | Every row is `linked` or `unchanged`. |
| `1` | Report (`ok: false`) | `sso link apply failed` | At least one row failed. Nothing stored. |
| `1` | Nothing | Static redacted error | Invocation, database, identity, bounds or JSON structure error. |

## List

`sso-link-list` is read-only and writes no event:

```json
{
  "format": "formalys.sso-link-list.v1",
  "links": [
    {
      "user": "alice",
      "app": "inventory",
      "role": "designer",
      "at": 1798000000,
      "fingerprint": "0b836f6133a6fffb"
    },
    {
      "user": "bob",
      "app": "inventory",
      "role": "viewer",
      "at": 1798000000,
      "fingerprint": "1f74739c3fddf108"
    }
  ]
}
```

- `links` is sorted by `user`. An empty list is `"links": []`.
- `at` is the Unix time (seconds) when the link was stored.
- `fingerprint` is the first 16 hex characters of the SHA-256 of
  `issuer || 0x00 || subject`. It lets an operator tell two links apart without
  showing the raw values. The example values above are for
  the synthetic `https://idp.example.test` subjects in the plan.
- Raw `issuer` and `subject` never appear in stdout or stderr.

## Revoke

`sso-link-revoke DB INSTANCE ENV ORIGIN USER` removes one account's link.

- An invalid `USER` identifier → `400`.
- No link for that user → `404 "no sso link for this user"`. Nothing changes.
- Otherwise the link is deleted, one `sso.unlink` event is written (target =
  the user, app = the app stored on the link), and stdout shows:

```json
{"ok":true,"user":"alice","revoked":true}
```

## Invalidation on re-issue

A link is a snapshot of the account's app and effective role. If the account
changes, the link no longer matches, and it is removed:

- `issue` (re-issuing an existing user) compares the new app and effective role
  with the stored snapshot, in the same transaction.
  - If either differs, the link is deleted and one `sso.unlink` event is written
    (target = the user).
  - If both are unchanged, the link stays.
- `issue` resets `editor` to `0`. So an `editor` link is removed when the user is
  re-issued as a plain viewer.
- Granting or revoking `editor` in the web member editor does the same check: if
  the new effective role (`editor` or `viewer`) differs from the stored link role,
  the link is deleted and one `sso.unlink` event is written in the same
  transaction. A link whose role already matches stays.
- Deleting the principal removes its link through `ON DELETE CASCADE`.

After a removal, the operator must re-run preflight and apply if the account
should be linked again.

## Audit events

| Action | When | Target | App | User |
|---|---|---|---|---|
| `sso.link` | A new or refreshed link is stored by apply | the user | the row's app | the operator audit identity (`@operator`) |
| `sso.unlink` | Revoke, or re-issue or editor grant/revoke that changes app or effective role | the user | the stored link's app | the operator audit identity (`@operator`) |

- Events are written only on success, and only for rows that changed. `unchanged`
  rows and failed applies write nothing.
- The `revision` is the app's current revision.
- Events never contain a raw `issuer` or `subject`, in any column.

## Limits

- Synthetic data only in this release.
- Apply limits: 256 KiB of input, 1 to 1000 rows, all or nothing.
- One link per account and one account per `(issuer, subject)`. A second identity
  for the same account, or a second account for the same identity, must be
  handled by hand after revoking the first link.
- Links are stored only for accounts that already exist in the database. Creating
  an account is still `issue`.
- No IdP configuration, no issuer allowlist per environment and no subject
  lifecycle rules. The open questions in
  [SSO mapping preflight](sso-preflight.md#open-idp-questions-before-live-sso)
  still apply.

## Not yet

These are **not** part of 0.28 and are not scheduled by this document:

- **Live login.** No OIDC or SAML flow, no callback, no token or JWKS check, and
  no session created from a link. `sso_links` is not used for authentication.
- **IdP configuration.** No issuer or tenant registration, no discovery and no
  metadata import.
- **Web management.** No web API or UI creates, lists or revokes links. The only
  web change is the read-only `sso_linked` boolean in **My access** (see
  [web.md](web.md#operator-cli-commands) and the
  [web contract](web-contract.md#028-sso-links)).

Parity status and the remaining SSO gap are in [parity.md](parity.md).
