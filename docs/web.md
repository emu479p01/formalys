# Formalys web guide (synthetic local sandbox)

This guide covers the local browser UI and HTTPS API in
[`docs/web-contract.md`](web-contract.md), plus saved-form records, app catalog
settings, choice and reference fields, and JSON and CSV record transfer in
[`docs/records.md`](records.md). Use it only with synthetic data and trusted
local files. `DEV`, `UAT` and `PROD` can run as separate instances on one
server (see [public access](public-access.md#several-instances-on-one-server-0300)),
but Formalys is still a sandbox for synthetic data, not production hosting.
There is no hosted service, and there are no EMU compatibility claims.

For versioned ISV definitions and app-specific Designer permissions, see
[Shared form cores and app layers](shared-form-cores.md).

## Prerequisites and trusted local HTTPS

By default `formalys-web` binds IPv4 `127.0.0.1` on the port in `ORIGIN`. For
local work, use a lowercase `.test` hostname that resolves to `127.0.0.1` on
this machine (for example through `/etc/hosts` or a local resolver), with a
separate host per environment. From 0.29 the origin may also be a real domain,
with or without a port, and `--listen` or `serve-proxy` chooses where the
server listens; see [Public access](public-access.md).

| `ENV` | Example `ORIGIN` |
|---|---|
| `DEV` | `https://demo.test:8443` |
| `UAT` | `https://uat.demo.test:8444` |
| `PROD` | `https://prod.demo.test:8445` |

Create a certificate for the exact hostname with a local CA such as `mkcert`,
and make sure the browser trusts that CA:

```bash
sandbox=$(mktemp -d)
mkdir -p "$sandbox/tls"
mkcert -install
mkcert -cert-file "$sandbox/tls/demo.test-cert.pem" \
  -key-file "$sandbox/tls/demo.test-key.pem" demo.test
```

For another environment, issue a certificate for that environment's hostname
and use that same hostname in `ORIGIN`. Do not reuse a hostname across `ENV`
values. Keep the certificate key and database private; do not commit them.

Use certificate verification normally. Do not use insecure verification flags
or workarounds such as `curl -k`/`--insecure`, browser certificate-ignore
switches, or `NODE_TLS_REJECT_UNAUTHORIZED=0`.

## Upgrading an existing database

Upgrade notes for schemas 5, 6 and 7, and the offline backup verification and recovery
commands from 0.7, are in [upgrades.md](upgrades.md). Each upgrade needs a stopped
server and an offline backup first.

## Initialize, issue scoped keys offline, and serve

Build the workspace, then run the local CLI from the repository root. Key issue
is an offline operator command, scoped to one instance/environment/origin,
user, role and app:

```bash
cargo build --locked
formalys_web() {
  "${CARGO_TARGET_DIR:-target}/debug/formalys-web" "$@"
}
db="$sandbox/demo-web.db"
origin="https://demo.test:8443"

formalys_web init "$db" demo DEV "$origin"
formalys_web issue "$db" demo DEV "$origin" alice designer inventory \
  > "$sandbox/alice-designer.key"
formalys_web issue "$db" demo DEV "$origin" bob viewer inventory \
  > "$sandbox/bob-viewer.key"
formalys_web issue "$db" demo DEV "$origin" carol app-admin inventory \
  > "$sandbox/carol-admin.key"
chmod 600 "$sandbox/alice-designer.key" "$sandbox/bob-viewer.key" \
  "$sandbox/carol-admin.key"
```

`issue` prints exactly one 64-character lowercase hex key to stdout. Give a
user one app and the `designer`, `viewer` or `app-admin` role. In `DEV`,
issuing a designer key for a new app also provisions its starter form and
catalog, retaining the existing offline app provisioning. Issue `app-admin`
only for an existing app: in `DEV`, an app administrator may manage data
editing only for existing viewers of that app, and the role conveys no record
or design writes. Keep keys in private local files; never put them in
frontend storage or source control.

Rotate a key by running `issue` again for the same user, role and app. The new
key replaces the old one, invalidates all existing sessions for that user's
key and resets that user's supplemental privileges. Issue and rotate offline
with the operator workflow; there is no web key management endpoint.

Start the HTTPS listener against an existing database:

```bash
formalys_web serve "$db" demo DEV "$origin" \
  "$sandbox/tls/demo.test-cert.pem" "$sandbox/tls/demo.test-key.pem"
```

Open the `ORIGIN` in the browser. `DEV`, `UAT` and `PROD` databases use their
matching environment and hostname.

## Operator CLI commands

The `formalys-web` operator CLI runs offline against a local database. Commands
include:

- `init`, `issue USER designer|viewer|app-admin APP`, `serve CERT KEY`
- `core-publish`, `core-list`, `core-preview`, `core-apply`, `core-export`,
  `core-import`, `core-change-preview`, `core-change-apply`, `core-change-impact`
- `layer-grant USER APP LOC|CUS`, `layer-revoke USER APP LOC|CUS`
- `sso-preflight DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json` (0.27)
- `sso-link-apply DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT < plan.json`,
  `sso-link-list DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT`,
  `sso-link-revoke DB INSTANCE DEV|UAT|PROD https://HOST.test:PORT USER` (0.28)

### SSO mapping preflight (0.27)

`sso-preflight` reads a `formalys.sso-mapping-plan.v1` JSON plan from stdin and
checks it against existing accounts. It opens a stopped schema-9 database or
an offline backup in rollback-journal format and returns redacted JSON. It does not
link accounts, change login or make network calls, and the web UI is unchanged.
Exit `0` means every row is ready; exit `1` means a row failed or the input or
database was rejected. The full contract, issue codes and open identity-provider
questions are in [`sso-preflight.md`](sso-preflight.md). The synthetic example
plans are [`examples/sso-mapping-plan-valid.json`](../examples/sso-mapping-plan-valid.json)
and [`examples/sso-mapping-plan-invalid.json`](../examples/sso-mapping-plan-invalid.json).

### SSO account links (0.28)

`sso-link-apply` stores links from a `formalys.sso-mapping-plan.v1` plan, but
only when every row passes the [preflight](sso-preflight.md) checks and the two
link checks (codes 12 and 13). It is all or nothing and runs in one write
transaction. `sso-link-list` prints redacted links with a fingerprint, and
`sso-link-revoke` removes one account's link. Every change is audited as
`sso.link` or `sso.unlink`. Links are stored on web schema **10**, which
`db::open` migrates from 9 on the first writable open. Re-issuing an account
with a different app or effective role removes its link.

There is **no SSO login** in 0.28. Nothing reads the links to sign anyone in. The
Framework Admin runs these commands with shell access, and no web API or screen
creates, lists or revokes links. The full workflow, report formats, issue codes
and limits are in [SSO account links](sso-links.md). The HTTP contract for the
My access row is in [web-contract.md](web-contract.md#028-sso-links).

## Browser workflow

1. **Sign in.** Enter the issued key on the public page. Login sets a secure
   session cookie in the browser; the page never stores keys or sessions in
   JavaScript storage. The page displays `ENV` and `ORIGIN`.
2. **Use the menu and tabs.** The authenticated workspace uses the catalog
   menu with three stable IDs: `designer` (**Designer**), `records`
   (**Records**) and `members` (**App Admin**). The UI filters `members` by
   `is_admin` and shows it only to app administrators. All roles can read their
   app's form, catalog and records. **App Admin** is for app administrators
   managing viewer data editing in `DEV`. From 0.25, every signed-in role in
   `DEV`, `UAT` or `PROD` also sees **My access** (`#btn-my-access`) in the
   session masthead beside **Sign out**, opening a session access
   summary above the workspace tabs without switching tabs or touching unsaved
   drafts, and from 0.26 it includes **Active sessions** (`#my-sessions-section`)
   to inspect current session expiry and sign out other active sessions for your
   account after explicit confirmation; see
   [My access panel (0.25)](#my-access-panel-025) and
   [Active sessions in My access (0.26)](#active-sessions-in-my-access-026)
   below.
3. **Designer tab.** A `viewer`, an `app-admin` and any designer on a
   read-only form see the form and catalog without save controls. Only a `DEV`
   designer can save changes. Edit app settings (name, description and menu
   labels) in the catalog panel, and add, edit, remove and reorder fields,
   check the live preview, then choose **Save revision**. Choice fields accept
   an options list; reference fields point to a record selected from the
   paginated **Records** list.
4. **Save the form.** Saving sends the current revision with the exact form
   shape. The server validates a trimmed nonempty title, 1–32 fields with
   unique labels up to 80 Unicode characters and no control characters,
   allowed kinds (`text`, `number`, `date`, `checkbox`, `choice`, `reference`),
   and a total body limit of 32 KiB. A `choice` field requires `options` with
   2–30 unique trimmed strings of 1–80 characters, and its value is an exact
   option string. A `reference` field has no options and holds a positive
   record ID in the same app. No other kind accepts `options`, and their old
   shape is preserved.
5. **Save catalog settings.** The complete catalog shape carries revision,
   name, description and the three menu entries. Name is 1–80 characters,
   description 0–300 characters and unique labels are 1–40 characters. Only a
   `DEV` designer can edit the current app; a stale revision returns `409`,
   and a successful save increments the catalog revision.
6. **Records tab.** Read saved-form records for the current form, with
   one-based pages of 20 rows, newest ID first, and optional literal substring
   search up to 100 characters. Only a `DEV` designer or a `DEV` viewer granted
   editor access can create, update or delete records; `UAT` and `PROD` are
   read-only, and an app administrator has no record writes. Values align with
   the saved field order, with typed values and `null` for optional blanks.
   Choice controls offer the configured options; reference pickers load
   candidates from paginated `GET /api/records` and show `#id`. Deletes are
   permanent, row versions increase on update, and stale form or row writes
   return `409`. Referential integrity is enforced on create, update, delete
   and import. Activity logs show mutation outcomes without submitted field
   values. See [`records.md`](records.md) for exact validation and API shapes.
   From 0.8, the **Report** button opens a printable preview of the current applied search; see below.
   From 0.11, click a column header (the ID or a field label) to sort the list.
   Each header is a `button.sort-button` inside its `th`, and `aria-sort` marks
   the active column. A new column sorts ascending, except ID, which starts
   descending. Clicking the active column toggles its direction. Blank values
   always sort last, in both directions. Changing the sort reloads page 1 with
   the current applied search, and the sort stays while you page and search.
   **Report** and **Download CSV** use the same sort and search as the list. The
   report meta line shows `Sorted by <label> (ascending|descending)`, or
   `Newest first` for the default. The sort returns to newest first when the app
   changes, when the form reloads or its revision changes, and on sign-out.
   From 0.12, a filter narrows the list to one value of a choice or Yes/No
   field. Click an option, **Yes**, **No** or **Blank** in the report summary to
   apply it (see below). The active filter shows as a `div.records-filter` chip
   in the toolbar, with its own **Clear filter** button that reloads page 1
   without the filter. The filter combines with the search and the sort, and the
   report meta line shows `Field filter` as `<label>: <value>` or `None`. It
   resets on the same events as the sort.
   From 0.13, the Records toolbar has a **Views** select (`select#records-view`).
   Its first option is **All records**, followed by one option per saved view,
   by name. Choosing a view applies its search, sort and filter on page 1 and
   puts its search text in the search box. A view whose stored settings no
   longer fit the saved form is listed as `<name> (needs update)` and is
   disabled. The view stays selected until you change the search, sort or
   filter, which returns the select to **All records**. Applying a view reloads
   the list and is guarded like search, so an unsaved record edit or an open
   import preview is not lost silently. Every app reader sees the select and can
   apply views. Only a `DEV` designer sees **Save view** and **Delete view**.
   **Save view** opens an inline form (`input#view-name`, at most 60
   characters) with **Save** and **Cancel**, and saves the currently applied
   search, sort and filter. **Delete view** is enabled while a view is selected
   and asks for confirmation first. The list of views reloads after each change
   and when the app or form changes, and is cleared on sign-out. See
   [Saved views (0.13)](#saved-views-013) below.
7. **Transfer records.** The Records tab has a transfer panel for export and
   import using the local `formalys.records.v1` package, plus CSV record import
   from 0.14, with no keys or grants and no EMU compatibility claims. Export is
   available to app readers and returns all rows in ascending ID order within
   limits of 100 rows and 24000 serialized bytes. JSON package import is limited
   to `DEV` data writers: the app must match and fields must match the exact
   current schema. Preview returns a token and count; confirm applies with
   `{ok:true,count}`, appends fresh rows and remaps reference IDs within the
   package only. The whole batch is validated, previews are single-use and bound
   to actor, app, package and current form revision, stale or replayed tokens
   return `409`, invalid packages return `422`, and no partial writes occur.
   From 0.14, `DEV` data writers also see `.csv-import-controls` inside
   `.transfer-panel` (right after the JSON import controls) with a CSV file
   picker (`accept=".csv,text/csv"`, `aria-label="Import records CSV"`), a
   **Preview CSV import** button, an inline error alert (`.csv-import-error`,
   `role="alert"`), and an inline preview box (`.csv-import-preview`). Preview
   checks the CSV without writing rows and shows `CSV ready: N records to add`
   (plus ` (ID column ignored)` when a leading `ID` column was stripped),
   **Apply CSV import** and **Cancel CSV import**. Applying appends the `N`
   records atomically without touching existing records, reloads page 1 of
   Records with the default sort and empty search/filter, shows
   `Imported N records from CSV.`, and refreshes the activity log. While a CSV
   import preview is open, switching tabs, views, search, sort or report filters,
   or leaving the page, warns before discarding it. See
   [CSV record import (0.14)](#csv-record-import-014) below.
8. **Compatible form changes (0.16).** While the app has records, the Designer
   saves compatible changes: rename fields, make required fields optional,
   append choice options and append optional fields. Other structural changes
   return `409`. See [compatible form changes](#compatible-form-changes-016).
9. **App Admin tab.** In `DEV`, an app administrator can list existing viewers
   of the same app and grant or revoke their data-editing access with
   `POST /api/members` (unchanged from earlier releases). When
   `GET /api/members` returns `manageable: true` (a `DEV` app-admin only),
   the tab also supports viewer lifecycle through `POST /api/members/manage`:
   **Add viewer** creates a new viewer and shows a one-time access key in
   `.member-key-box` (never stored in `localStorage`); **Rotate key** and
   **Remove** appear on viewer rows only (never on designers or app-admins).
   Rotate issues a new key and signs out every active session for that viewer
   immediately; remove deletes the principal plus that user's `sessions` and
   `import_previews` rows. `UAT`/`PROD` app-admins see a read-only members table
   (`manageable: false`) with no create, rotate or remove controls. The role
   never targets self, designers, administrators or foreign apps, and conveys
   no record or design writes. Authorization is rechecked on each operation,
   including active sessions. Successful lifecycle operations are audited as
   `member.create`, `member.rotate_key` and `member.remove` with the target
   username and current form revision, and never log issued keys. Reissuing any
   offline key still resets supplemental privileges and sessions.
10. **Resolve conflicts explicitly.** If the server returns `409` because the
    form revision, catalog revision or import preview is stale, the page keeps
    the draft and reports the conflict. Reload the latest form or catalog,
    review or re-apply your changes, preview, and save again. It must not
    silently overwrite newer changes.
11. **Sign out.** Logout clears the session cookie and returns to the
    signed-out state. A rotated key also ends existing sessions.

Successful form saves update the form revision, and catalog saves increment the
catalog revision. Record, catalog and transfer endpoints inherit cookie
authentication, app scope derived from the session, exact POST `Origin`, JSON,
the 32 KiB request limit and the optional `X-Formalys-Scope` precondition;
responses include `can_write` and `is_admin` where documented. The
authenticated audit endpoint returns the latest 50 app events, newest first,
and mutations and denials are audited without submitted field values. API
replies are JSON; POST requests require an exact `Origin`,
`application/json`, and the session cookie (login excepted), and the public
page uses only local CSS and JavaScript resources. Existing static `/app.js`,
`/style.css` and `/records.css` routes remain, and the backend adds
`/catalog.css` from `web/catalog.css`; there are no external dependencies.

## Instance updates (0.32)

On a 0.32 kit or image, a designer with an explicit local update grant can open **Instance updates** in the signed-in masthead. The grant is per user and app and applies in DEV, UAT and PROD. The allowlist starts empty. App admins cannot grant this permission.

On the server, grant or revoke access for an existing designer:

```bash
./formalys-home update-operator grant alice inventory
./formalys-home update-operator list
./formalys-home update-operator revoke alice inventory
```

For Compose, use the running service and the same project and volume:

```bash
docker compose exec formalys /opt/formalys/entrypoint.sh update-operator grant alice inventory
docker compose exec formalys /opt/formalys/entrypoint.sh update-operator revoke alice inventory
```

A grant is bound to the designer's current key. Reissuing the key requires a new grant. Revocation blocks future requests and queued jobs; a switch already underway completes or recovers. Before restoring an older app backup, revoke grants and grant them again afterward.

The panel shows the running, previous, highest healthy, latest checked and staged versions, release notes, eligibility and the last switch result. Check for a release, download it or upload an offline bundle, then select an eligible version and confirm **Apply**. To return to an eligible previous version, confirm **Roll back**. Staging keeps the service running. Apply and rollback briefly interrupt it. The page retains the receipt in the tab and polls after the service returns to show the result. If it cannot confirm the result, it displays the receipt ID; sign in again if the session expires. After a successful switch, use **Reload to use the new version** after saving or discarding unsaved changes. The page does not automatically repeat update requests.

The separate update audit log is in `$STATE/updater/state.sqlite3` (`$STATE` is the instance data directory). It records update and grant activity, including time, actor, operation, phase, source and target versions, transaction ID and error when present. It survives application rollback. See [upgrade notes](upgrades.md#moving-to-032) for the first installation, recovery and security limits.

## Roles and permissions

This table shows what each role may do in each environment. `DEV` is the only environment where data and designs can change. `UAT` and `PROD` are read-only simulations. The checks are enforced on every request, including on active sessions.

| Capability | DEV designer | DEV viewer | DEV app-admin | UAT / PROD simulation |
|---|---|---|---|---|
| Read assigned form, catalog, records and recent app history | Yes | Yes | Yes | Yes |
| Change title, field types, order, required status, choices and references | Yes | No | No | No |
| Edit app name, description and menu labels in **Designer** | Yes | No | No | No |
| Save form or catalog changes against the current revision | Yes | No | No | No |
| Create, update and delete saved-form records | Yes | Editor grant required | No | No |
| Open a printable record report of the applied search (0.8) | Yes | Yes | Yes | Yes |
| Download the record report as CSV (0.9) | Yes | Yes | Yes | Yes |
| See the record summary charts in the report (0.10) | Yes | Yes | Yes | Yes |
| Sort records by column (0.11) | Yes | Yes | Yes | Yes |
| Filter records by a choice or Yes/No value (0.12) | Yes | Yes | Yes | Yes |
| Export records package | Yes | Yes | Yes | Yes |
| Import records package | Yes | Editor grant required | No | No |
| Import records from CSV (0.14) | Yes | Editor grant required | No | No |
| Manage viewer data-editing access in **App Admin** | No | No | Yes, existing viewers only | No |
| Create, rotate key or remove viewers in **App Admin** (0.15) | No | No | Yes, `DEV` only | No |
| Read form history list and saved revisions | Yes | No | No | Designers only |
| Restore an earlier saved form as a new revision | Yes | No | No | No |
| Apply a saved view in Records (0.13) | Yes | Yes | Yes | Yes |
| Save or delete a saved view in Records (0.13) | Yes | No | No | No |
| Inspect session access, active sessions and sign out other sessions in **My access** (0.25–0.26) | Yes | Yes | Yes | Yes |
| Manage instance updates (0.32) | Local update grant required | No | No | Designer with local update grant |

Rules behind the table:

- An editor grant applies only to an existing `DEV` viewer of the same app. An app administrator can grant or revoke only data editing. That role conveys no record or design writes, and cannot target self, designers, administrators or users of other apps.
- From 0.15, a `DEV` app administrator can create viewers (with a one-time issued key), rotate a viewer's access key (invalidating active sessions immediately) and remove viewers. Designers, other app-admins, `UAT` and `PROD` app-admins and non-administrators cannot use these operations, and the endpoint never targets designers, app-admins or principals in other apps. Reissuing any key resets that user's supplemental privileges and sessions.
- Each web identity belongs to one app. The catalog always includes the three stable menu IDs `designer`, `records` and `members`, with unique labels. Only a `DEV` designer can save catalog changes.
- Saved views, CSV imports and form history follow the designer and editor rules above. The exact routes and status codes are in [web-contract.md](web-contract.md) and [records.md](records.md).

## Form history (Designer tab)

Designers of the app see **Form history** in the Designer tab. Viewers and app
administrators do not. Designers can read history in `DEV` and in the read-only
`UAT` and `PROD` simulations. Only a `DEV` designer can restore.

1. **List.** The `.history-panel` shows saved revisions in `.history-list`, 20
   per page, newest first, as `.history-row` entries with revision, title,
   user (blank for the migration seed), time and `restored_from` when present.
   Use the pager for older pages; the server reports whether more exist.
2. **Compare.** Selecting a revision opens `.history-compare`. It sets the saved
   title and every field, choice option and reference beside the current saved
   form, and marks differences with `.history-changed`. Historical text is shown
   as plain text, never as markup.
3. **Restore.** A `DEV` designer chooses the restore action in `.history-actions`
   and then confirms explicitly. The request names the current revision and the
   chosen source. On success the page refreshes the form and history and shows
   the new revision.
4. **Protection.** Unsaved form and catalog drafts stay in place, so a restore
   cannot overwrite them. A restore against a stale revision returns `409`:
   reload, review and try again. A field change that conflicts with existing
   records is refused with `409`; a title-only restore is allowed while records
   exist.
5. **Styling.** Styles come from the embedded `/style.css`. The page uses no
   inline styles and no external resources.

## Printable record report (0.8), CSV download (0.9) and summary charts (0.10)

Use **Report** in the Records tab to get a printable view of the saved form's
records. It uses the search applied in the Records list, not unapplied text in
the search box. Every authenticated app reader can open it, in `DEV`, `UAT` or
`PROD`.

1. **Preview.** The report opens in `section#record-report.report-panel`, a
   direct child of the page body outside the workspace, and is hidden while
   closed. It shows the visible app, environment, saved form title, revision,
   the applied filter, the applied saved view (0.13) in a **View** row showing
   its name or `None`, the match count, and every labeled column including
   `ID`. Empty results and the limit message appear as text. The controls are
   in `.report-actions`, the metadata in `.report-meta`, the scrollable area in
   `.report-scroll`, and the table in `.report-table`; `.report-empty` marks an
   empty result.
2. **Values.** Text and choice values are shown as safe text, references as
   `#id`, booleans as Yes/No and null as a dash. Long text wraps.
3. **Summary (0.10).** Above the table, the report has a **Summary** section for
   every choice and checkbox field in the saved form, in form order. Other field
   kinds are left out, and with no choice or checkbox field the section is not
   shown. Each field has a horizontal bar chart with one bar per value. Choice
   options come in option order, zero counts included, then **Blank** for empty
   values. **Other** counts values left from an older revision that the current
   options no longer list, and appears only when it is not zero. A checkbox field
   shows **Yes** and **No**, then **Blank** when there are blanks. Below the bars,
   a legend lists each value in the same order with its count and its share of
   the matching records. The total line reads `N matching records`. The chart
   has an accessible label.

   The summary uses the same search as the report and is requested with it, so
   it counts every matching record, not only the first 250 rows. It still shows
   when the report itself is refused. It is capped at 10000 matching records;
   above that it shows an error message and no partial chart. On paper the
   summary prints above the table. Print styles try to keep each field's chart
   on one page, and the bars use outlines or patterns so they stay visible in
   black and white.
   From 0.12, each legend item for an option, **Yes**, **No** or **Blank** is a
   `button.summary-filter` around its text. **Other** stays plain text and cannot
   be clicked. Clicking applies that value as the Records filter, on page 1 with
   the current search and sort, and then refreshes the open report, its summary
   and the CSV readiness. Like a re-sort, the click is refused with a report
   status message while record edits are unsaved or an import preview is open.
   The active value has `aria-pressed="true"`.
4. **Print.** **Print** calls `window.print()` only when the report is ready
   and matches the current response. The browser's own "Save as PDF" is
   optional. Print styles show only the report while it is open, hide the
   controls and avoid clipping many columns (up to 32 fields). On paper each
   record is stacked as its own block and every cell, including `ID`, carries
   its column name from `data-label`, in place of a repeated table header.
5. **Download CSV (0.9).** **Download CSV** sits next to **Print** in
   `.report-actions` as `button#btn-report-csv`. It is enabled only when the
   report is ready and shown, the same as **Print**, and it is disabled on
   errors and after **Close**. It downloads the CSV for exactly the search shown
   in the report, not unapplied text in the search box. The file is saved
   through your browser's normal download; no popup window opens. The name is
   `<app>-records-r<revision>.csv` for the app and saved form revision shown,
   or `records.csv` if the server name does not match that pattern. If the
   session, app or report changes while the download is in flight, the response
   is discarded. On a refusal (413, 422 or another error) the message appears in
   the report panel and the shown report stays in place. The button is hidden
   when you print.
6. **Close.** **Close** removes the report. The report is also cleared on
   navigation, page refresh, logout and any session change. Stale responses are
   ignored, and unsaved drafts elsewhere in the page are protected.
7. **Limits.** At most 250 matching rows and 2 MiB of serialized JSON. Above
   either limit the page shows the limit message and no rows, and it never
   prints a partial list. The CSV download has the same 250-row limit and a
   2 MiB limit on the whole file, including the BOM, and a refused download
   saves no partial file. Narrow the search and try again.

### CSV file (0.9)

The CSV has the same permissions and search as the report: every authenticated
app reader can download it, in `DEV`, `UAT` or `PROD`. The first row is `ID`
followed by each field label in form order. There is one row per matching
record, newest ID first. Values are shown as in the report: text and numbers as
stored, choices as their stored value, references as `#id`, booleans as Yes or
No, and null as an empty cell.

- The file starts with a UTF-8 byte order mark, so Excel shows Thai and other
  non-ASCII text correctly. Lines end with CRLF and every cell is quoted.
- A cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return gets
  an apostrophe in front, so a spreadsheet does not run it as a formula.
  Numbers stored in a number field are left as numbers, so `-3` stays `-3`.
- A line break inside a text value stays inside its quoted cell.

**CSV privacy.** The CSV can contain personal data from your records. Keep the
downloaded file in a private folder, share it only through channels approved
for that data, and delete copies you no longer need. Each successful download
and each domain refusal is recorded in the app activity as `report.export`,
without the search text or any field values.

### API: GET /api/report.csv (0.9)

`GET /api/report.csv?q=term` returns the rows of `GET /api/report` as
`text/csv; charset=utf-8` with `Content-Disposition: attachment`. The `q` rules,
the session app, the Origin/Host and `X-Formalys-Scope` guards and the limits
match the JSON report. A success is `200`. Refusals (`413` for limits, `422`
for query errors, and the other JSON errors) return the normal JSON error and
never a partial CSV. The exact file shape and headers are in
[`web-contract.md`](web-contract.md).

**Print privacy.** The report lives only in page memory while it is open. It is
not written to local storage, cookies, an external service or a popup window.
Whatever you print or save as PDF leaves the page through your browser's own
dialog, so use synthetic data only and keep printed or PDF copies out of shared
folders.

### API: sort on records and reports (0.11)

`GET /api/records`, `GET /api/report` and `GET /api/report.csv` accept two
optional keys, `sort` and `dir`. `sort` is `id` or a field's position in the
saved form, and `dir` is `asc` or `desc`. The default is `sort=id` with
`dir=desc`, which is the newest-first order used before. A bad value, an
out-of-range field or a duplicate key returns `422`. `GET /api/report/summary`
does not accept either key. The exact shape is in
[`web-contract.md`](web-contract.md).

### API: value filter on records and reports (0.12)

`GET /api/records`, `GET /api/report`, `GET /api/report.csv` and
`GET /api/report/summary` accept an optional filter. `field` is the zero-based
index of a choice or checkbox (Yes/No) field. It must come with exactly one of
`value` or `blank=true`. A choice `value` must match one of the field's current
options exactly, a checkbox `value` is `true` or `false`, and `blank=true`
matches empty and missing values. The filter combines with `q`, and with `sort`
and `dir` on the list, report and CSV. The summary still rejects `sort` and
`dir`. Any other field kind, an unknown option, an empty value, `value` or
`blank` without `field`, both together, or a duplicate key returns `422`. Each
response carries `"filter"`, which is `null` when no filter is set. The filter
is not written to the audit log. The exact shape is in
[`web-contract.md`](web-contract.md).

### API: GET /api/report/summary (0.10)

`GET /api/report/summary?q=term` returns the counts behind the Summary section,
as JSON with `app`, `title`, `revision`, `total` and `fields`. The `q` rules,
permissions, guards and session app match `GET /api/report`. Only choice and
checkbox fields are listed, and `total` is not capped at 250. A success is
`200`. More than 10000 matching records return `413` with no counts. The exact
shape is in [`web-contract.md`](web-contract.md).

## Saved views (0.13)

A saved view is a named search, sort and value filter for the Records list of
one app. Views are stored in the database under schema 6. Every authenticated
app reader can list and apply them in `DEV`, `UAT` or `PROD`. Only a `DEV`
designer can create or delete a view. A view cannot be edited in place, so
delete it and save it again.

- **Names** are 1–60 characters, sent exactly as typed without leading or
  trailing spaces, and are unique per app ignoring case. An app holds at most
  20 views.
- **Stored settings** are the search text, the sort and the value filter, plus
  the form revision and the user who saved the view.
- **Valid flag.** Each time the list is read, the server checks the stored
  settings against the current saved form. A view that no longer fits, for
  example after a form change, is still listed, with `valid` false and
  "needs update" in the select. The flag is recomputed against the current
  saved form, so the view becomes valid again if the form is restored or
  changed back. It can also be deleted and saved again.
- **Transfer and history.** Views are not part of the records export or import
  in 0.13. Restoring an earlier form revision does not change views.
- **Audit.** Creating and deleting a view are recorded as `view.create` and
  `view.delete`, including refusals, with the view id as target and no name,
  search text or filter values.

### API: /api/views (0.13)

`GET /api/views` returns the views of the session app. `POST /api/views`
creates or deletes one with a JSON body, using the same Origin, JSON and cookie
guards as other POST requests:

```json
{"op":"create","name":"Open items","q":"","sort":{"by":"id","dir":"desc"},"filter":null}
```

Delete sends `{"op":"delete","id":N}`. Create returns `{"ok":true,"id":N}` and
delete returns `{"ok":true}`. Invalid names, search text, sort or filter return
`422`. A duplicate name returns `409` with "view name already exists", and a
full app returns `409` with "too many views". Non-designers get `403`, and a
delete for a view in another app returns `404`. The exact shapes and errors are
in [`web-contract.md`](web-contract.md).

## App Admin viewer lifecycle (0.15)

`POST /api/members/manage` is a tagged JSON body (`op` is `create`, `rotate` or
`remove`; unknown fields are rejected) under the usual POST guards (`401` without
a session, `412` on `X-Formalys-Scope` mismatch, exact `Origin`, JSON and 32 KiB
limit). Responses inherit the global `/api/*` `Cache-Control: no-store` policy.
`GET /api/members` and `POST /api/members` stay unchanged. Web schema remains 6
(reusing `principals`, `sessions` and `import_previews`).

Only a `DEV` app-admin (`admin && dev`) may call the endpoint; designers,
viewers, editor-viewers and `UAT`/`PROD` app-admins receive `403
permission denied`.

- **Create** sends `{"op":"create","user":"...","editor":true|false}`. The
  `user` must pass `validate_identifier` (`[a-z][a-z0-9_-]{0,47}`, same as CLI
  `issue`) or the server returns `422` `invalid user identifier`. Creating
  `self.user` returns `403`. At most 50 principals per app (`409` `too many app
  members`). If the username already exists in any app, the server returns `409`
  `user name is not available` (a generic message that does not distinguish
  same-app from cross-app). On success the server inserts a `viewer` principal
  and returns `{"ok":true,"user":"...","key":"..."}` once; the key is never
  stored in plaintext or logged. Audit: `member.create`.
- **Rotate** sends `{"op":"rotate","user":"..."}`. The target must be a non-admin
  `viewer` in the session app, not `self.user`, or the server returns `403`. In
  one `IMMEDIATE` transaction the server updates the key digest and
  `DELETE`s all `sessions` for that user, then returns `{"ok":true,"user":"...","key":"..."}`.
  Existing session cookies for that viewer fail on the next request with `401`.
  Audit: `member.rotate_key`.
- **Remove** sends `{"op":"remove","user":"..."}` with the same target rules as
  rotate. In one transaction the server deletes `sessions` and `import_previews`
  for that user, then deletes the `viewer` principal, and returns
  `{"ok":true,"user":"..."}`. Audit history for past actions remains; the
  username may be created again later. Audit: `member.remove`.

Invalid JSON, unknown `op`, or missing/extra fields return `422` `invalid member
management request` (audited as `member.manage` with `ok: false`).

When `manageable` is true, the UI shows `.member-create-form` (not nested in
another form), inline `.member-error` for `403`/`409`/`422` messages, viewer-row
`.member-row-actions` with **Rotate key** and **Remove** (each confirmed through
`#confirm-bar`), and a one-time `.member-key-box` until dismissed or cleared on
sign-out, tab change or app change.

## CSV record import (0.14)

`DEV` data writers (a `DEV` designer or a `DEV` viewer granted editor access)
can import new records from a CSV file in the Records transfer panel. Web schema
stays 6: CSV previews reuse `import_previews` with domain-separated digests and
no database migration. Viewers without editor access, app administrators without
editor access, and `UAT` or `PROD` callers cannot see the controls and receive
`403` from the API.

- **CSV syntax and UTF-8 BOM.** Expects RFC 4180 CSV with an optional leading
  UTF-8 BOM (`\u{FEFF}`), `CRLF` (`\r\n`) or `LF` (`\n`) line endings, an
  optional trailing newline, and quoted cells supporting `""` escapes and
  embedded commas or line breaks. Malformed quoting returns `422`
  (`invalid csv syntax`), and any row whose column count differs from the header
  row returns `422` (`csv row column count mismatch`).
- **Headers and optional leading `ID` column.** The first row must match the
  saved form's `fields` labels in exact order, case-sensitively: either
  `[label0, label1, ...]` or `["ID", label0, label1, ...]`. When a leading `ID`
  column is present and the remaining headers match `form.fields`, the `ID`
  column is ignored (`ignored_id_column: true`) so CSV files downloaded from 0.9
  `GET /api/report.csv` re-import cleanly as new appended records. Any other
  header row returns `422` (`csv headers do not match form fields`).
- **Size and row limits.** The raw `csv` string is capped at 24,000 UTF-8 bytes
  (`413`, `csv import is larger than 24000 bytes`; checked client-side before
  upload as well) and 1–100 data rows (`422`, `csv has no records` for 0 data
  rows or `csv import is limited to 100 rows` above 100).
- **Cell conversion and validation.** An empty cell (`""`) becomes `null`.
  Non-empty `text`, `date` and `choice` cells keep their string values; `number`
  trims whitespace and parses a finite number (`422` `invalid number in csv`
  otherwise); `checkbox` trims whitespace and accepts case-insensitive
  `yes` / `true` / `1` (`true`) or `no` / `false` / `0` (`false`) (`422`
  `invalid checkbox in csv` otherwise); `reference` strips an optional leading
  `#` (so `#42` from 0.9 CSV exports round-trips) and parses a positive integer
  record ID (`422` `invalid reference in csv` otherwise) that must already exist
  in the same app (`422` `referenced record does not exist`). Every converted
  row must pass the saved form's validation rules (`422`
  `csv row failed form validation` otherwise) before any row is written. Error
  messages never echo cell values or CSV text.
- **Two-step preview and append-only apply (`POST /api/import-csv`).**
  - **Preview** sends `{"csv":"..."}` (or `"token":null`), validates every row
    and reference target, stores a 600-second preview digest prefixed with
    `"csv:"` (preventing cross-replay with JSON `POST /api/import` tokens), and
    returns `{"token":"...","count":N,"revision":R,"ignored_id_column":true|false}`.
  - **Apply** sends `{"csv":"...","token":"..."}`, consumes the single-use
    preview matching the user, app, CSV rows and current form revision (`409`
    `preview expired or changed, preview again` if expired, replayed,
    cross-replayed, or if the CSV or form revision changed), re-validates all
    rows and references inside the write transaction, appends all `N` new
    records at version 1 atomically without modifying existing records, and
    returns `{"ok":true,"imported":N,"revision":R}`.
- **Audit.** Preview and apply are recorded as `record.import_csv.preview` and
  `record.import_csv.apply` on both success and domain refusals, with
  `target: null` and the current form revision, and never log CSV contents,
  filenames, headers or cell values.

## Compatible form changes (0.16)

While records exist, a form save (`POST /api/form`) or restore (`POST /api/restore`)
is accepted when the new fields are a compatible evolution of the current fields:

- every existing field keeps its position and kind; its label may change;
- required may change from required to optional, never the reverse;
- for choice fields, the options start with the current options in the same
  order and only new options are appended;
- new fields are appended after the existing ones and must be optional.

Removing, reordering, changing a kind, making a field required, or removing,
renaming, reordering or inserting choice options is refused with `409` and the
form and records stay unchanged. With no records, any valid form is accepted.
When fields are appended, existing records of the same app read back with
`null` in the new columns; record IDs and revisions do not change. Saved views
stay valid after a compatible change.

## Automated option

For automated synthetic checks that exercise the same contract without manual
browser steps, run the smoke scripts from the repository root:

```bash
python3 scripts/web-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
./scripts/records-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/catalog-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
./scripts/history-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/report-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/views-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/csv-import-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/members-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/my-access-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
python3 scripts/my-sessions-smoke.py "${CARGO_TARGET_DIR:-target}/debug/formalys-web"
```

`python3 scripts/my-sessions-smoke.py` covers 0.26 self-service session
management (`GET /api/my-sessions` and `POST /api/my-sessions/sign-out-others`)
over loopback HTTPS: all signed-in roles (`designer`, `viewer`, delegated
`editor` and `app-admin`) across `DEV`, `UAT` and `PROD` while `GET /api/my-access`
stays unchanged, multi-session revocation preserving the current session and
other accounts without rotating access keys, idempotent re-revocation (`revoked: 0`),
expired-session exclusion, zero audit rows on `GET` and `422`,
`sessions.revoke_others` audit with `target: null`, strict guard/method/query/body
refusals, and zero sensitive fields.

`python3 scripts/my-access-smoke.py` covers 0.25 read-only session access
inspection (`GET /api/my-access`) over loopback HTTPS: unbound and layered
`DEV`, `UAT` and `PROD` apps across `designer`, `viewer`, delegated `editor`
and `app-admin`, live reflection of App Admin `editor` grants/revocations and
operator `layer-grant`/`layer-revoke` changes, `401`/`400`/`412`/`422`/`405`
refusals, zero sensitive fields, and zero audit rows written.

`python3 scripts/members-smoke.py` covers 0.15 App Admin viewer lifecycle over
loopback HTTPS: create with editor on/off and login checks, duplicate username
(same-app and cross-app) and 50-principal cap `409` refusals, rotate and remove
with immediate `401` on old sessions and failed login on old keys, `403`
authorization boundaries, `422` on invalid usernames, and audit entries
`member.create`, `member.rotate_key` and `member.remove` that never contain
issued key material.

`python3 scripts/designer-evolve-smoke.py` covers 0.16 compatible form changes
over loopback HTTPS: accepted and refused changes, records unchanged on
refusal, null-padded old rows in list, report and CSV, saved views and restore.

`scripts/csv-import-smoke.py` covers 0.14 CSV record import over loopback HTTPS:
round-trip export from `GET /api/report.csv` into `POST /api/import-csv`
preview and apply, append-only preservation of existing records, `403`
permission refusals for viewers, app-admins, `UAT` and `PROD`, `409` refusals
for replayed, modified or JSON/CSV cross-replayed preview tokens, `413` over
24,000 bytes, `422` validation, bad-reference and over-100-row refusals, and
audit entries without CSV cell values.

`scripts/views-smoke.py` covers 0.13 saved views over loopback HTTPS: create,
list and apply with the stored search, sort and filter, the permission rules,
`409`, `422` and `404` refusals, the 20-view limit, the valid flag, audit
entries without names or values, and an upgrade from a schema 5 database made
by the 0.12 binary, which keeps its records and gains the `saved_views` table.

`scripts/records-smoke.py` is executable and covers saved-form record CRUD,
schema locking, app-admin viewer permissions and `DEV` write scope.
`scripts/catalog-smoke.py` runs the executable catalog and transfer check for
catalog menu and settings, choice and reference fields, export/import limits
and preview safety, and the schema 4 upgrade path. `scripts/history-smoke.py`
covers form history, restore conflicts and permissions, and the schema 5 seed.
`scripts/report-smoke.py` covers the record report and its CSV export: shape,
newest-first order, search, the 250-record limit, roles, guards, CSV headers,
BOM, CRLF, quoting, the formula guard and audit entries without values. It also
covers the 0.11 sorting: the default order, each field kind in both directions
with blanks last, the ID tie-break, pages that concatenate to the full sorted
list, report and CSV following the same order, invalid values, the summary
rejecting `sort`, and viewer access. It also covers the 0.12 value filter:
choice options, Yes and No, blank and missing values, pages and totals under a
filter, the combination with `q` and `sort`, summary counts within the filter,
every `422` case, viewer access and the absence of the filter from the audit
log. It also covers the 0.10 summary: its
shape, counts equal to a tally of the report rows for the same search, zero
counts, blanks, checkbox fields, a total above 250 while the report is refused
with 413, refusals, viewer access and the `report.summary` audit entries without
the test markers.
They are the executable automated options alongside the manual HTTPS workflow
above.

## Exclusions

- Synthetic fixtures, fake identities and synthetic records only; do not use
  real customer data, real credentials, sensitive figures or confidential
  records. Keep offline database backups private.
- Loopback-only local sandbox with no public infrastructure: do not expose it
  through tunnels, public DNS, public interfaces or real certificates, and do
  not represent `DEV`/`UAT`/`PROD` as actual environments.
- No production identity provider, multi-tenant authorization, key recovery
  service or remote administration API.
- Browser writes are limited to a `DEV` designer for forms, form restores,
  catalog settings and saved views, plus record writes and imports by a `DEV` designer or a `DEV`
  viewer granted editor access; an app administrator may manage data editing
  for existing viewers in `DEV` and, from 0.15, create viewers (one-time key),
  rotate viewer keys and remove viewers when `manageable` is true. `UAT` and
  `PROD` forms, catalog and
  records are read-only simulations (from 0.26, any signed-in user in `DEV`,
  `UAT` or `PROD` may also revoke their own other active sessions via confirmed
  `POST /api/my-sessions/sign-out-others`, without changing app data, keys or
  grants). Field changes while records exist follow
  the compatible-change rule in [compatible form changes](#compatible-form-changes-016).
- Export contains no keys or grants. JSON transfer packages and 0.14 CSV imports
  are each limited to 100 rows and 24000 bytes and append fresh rows without
  overwriting existing records (JSON packages remap references within the
  package; CSV imports check references against existing records in the app).
  Neither local format makes any EMU compatibility claim.
- Never run older versions against an upgraded database; stop servers and keep
  a private offline backup first. Opening a schema 0, 3 or 4 database with
  0.5 upgrades it transactionally to schema 5, and with 0.13 through 0.16 to
  schema 6 (0.14 through 0.16 stay on schema 6).
- Saved views are per app and hold only a search, sort and value filter. They
  are not part of the records JSON or CSV export or import in 0.13 or 0.14.
- No third-party web resources, external dependencies, inline scripts or
  inline styles in the public page, and no keys or sessions in JavaScript
  storage. CSS hooks include `.catalog-panel`, `.catalog-form`, `.menu-row`,
  `.transfer-panel`, `.transfer-actions`, `.csv-import-controls`,
  `.csv-import-preview`, `.csv-import-error`, `.choice-options`,
  `.reference-picker` and `.catalog-description`.
- Printable reports (0.8), CSV downloads (0.9) and summary charts (0.10) are
  for synthetic data only. They are in-page and print through the browser's own
  dialog. CSV files are saved by the browser. No local storage, external service
  or popup is used, and printed, PDF or CSV copies are the user's to keep private.
- No TLS verification bypasses or insecure client flags. Stop and fix local CA
  or hostname trust instead.

## Draft recovery

If the session expires or a different account signs into another tab, the studio holds an unsaved draft in memory. Sign back in as the same designer on the same app in that tab. A newer server revision triggers the comparison view. Reloading the page, closing the tab or signing into another account discards the draft. Preview entries are temporary and never saved. A restore is a confirmed server action: it never replaces an unsaved draft, and a stale restore returns `409` until the page is reloaded.

For an optional DOM test with mock API responses, install jsdom in a disposable directory using Node.js 26 and npm. This test runs separately from the real TLS checks.

```bash
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts jsdom@31.3.0
NODE_PATH="$deps/node_modules" node scripts/designer-test.cjs
```

## Field layer history (Designer tab)

Designers of a bound app see **Layer history** beside the owner badge of each saved
field. The button is hidden in unbound apps. A field that is not saved yet has the button
disabled with the note "Save first to see layer history".

1. **Open.** Select **Layer history**, or press Enter or Space on it. The panel
   opens with a heading that receives focus. It calls
   `GET /api/field-provenance` for the selected layer and the saved revision. It
   does not change the selected layer, the draft or the field list.
2. **Read.** The panel shows the field ID, owner layer, kind and required flag—plus,
   for a field owned by a layer below the selected layer, the **Inherited label** and
   its source layer (`<label> (from <layer>)`)—then one step for each layer from the
   owner through the selected layer. Each step is **Defined**, **Changed** or
   **Inherited**, with its label override and the options it added or found already
   present. The last section gives the effective label and options, with the origin
   layer of each option.
3. **Restore an inherited label (0.23).** In `DEV`, when you can edit the selected
   layer and that layer's step has a saved label override on a lower-layer field, the
   panel offers **Use inherited label** (`.field-inherit-label-btn`). Choosing it
   updates the in-memory draft only and sends no request: it sets the field's draft
   label to the inherited label, marks the field card with **Inheriting label on save**
   (`.field-inherit-note`), disables the button ("Will revert to inherited label on
   save."), and marks the draft dirty (even when the saved override had the same text
   as the inherited label). Typing a custom label in that field's label input cancels
   the pending revert. Choose **Save revision** to send `POST /api/form?layer=L` with
   `inherit_labels`, clearing the layer's saved label override while keeping its
   appended choice options, other patches, higher layers, stable field IDs, existing
   records and unrelated edits in the same save so future lower-layer renames and core
   upgrades propagate. Revision conflicts (`409`, where **Keep draft for review**
   preserves pending `inherit_labels`), layer label clashes (`409`), dirty-draft
   warnings on layer switch or reload, and `layer.save` activity logging apply as usual.
   Web schema stays 9 and no new permission or grant is added.
4. **Saved state.** A banner reads "Saved state, revision N, viewed through <layer>".
   If the draft is dirty, it also reads "Your unsaved changes are not included."
5. **Stale responses.** If the saved form changed, the panel shows "The saved form
   changed. Reload the form to see current layer history." Reload to see the current
   state. The draft is kept. A field that is hidden through the selected layer shows
   "This field is not available through <layer>."
6. **Close.** Escape or **Close** closes the panel and returns focus to the button
   that opened it.

## Saved label overrides (Designer tab)

Designers of a bound app also see **Saved label overrides**
(`#layer-label-overrides-panel`) in the Designer tab, in `DEV`, `UAT` or `PROD`.
The panel is hidden for unbound apps, has no bulk write buttons, and writes
nothing to the server.

1. **Load.** Opening a bound form, switching `#layer-selector`, saving,
   reloading, resolving a conflict, or clicking **Refresh**
   (`#btn-layer-overrides-refresh`) sends one scoped
   `GET /api/layer-label-overrides?layer=<layer>` request for the saved
   revision. It never makes per-field `GET /api/field-provenance` calls, and it
   never alters `draft`, `dirty` or pending `inherit_labels`.
2. **Read.** The count badge (`#layer-overrides-count`) and ordered list
   (`#layer-overrides-list`) show every saved local field label override on the
   selected layer in published field order: the current saved label on that
   layer, **Matches inherited** when an explicit override matches the inherited
   label (`redundant: true`), **Inheriting label on save** when that field is
   staged to revert in the current draft,
   `Inherited: <label> (from <layer>)`, the monospace field ID and
   `Owner: <layer>`. Fields defined on the selected layer (`ISV` is always
   empty) and options-only patches are excluded, and layers above the selected
   layer are never disclosed.
3. **Open Layer history without losing drafts.** Choose **Layer history**
   (`.layer-override-history-btn`) on any row to open `#field-provenance-panel`
   for that field at the selected layer while keeping all unsaved draft edits
   and pending `inherit_labels` intact. In `DEV` on an editable layer, you can
   stage **Use inherited label** there and save with **Save revision** as usual.
   Closing **Layer history** returns focus to the button that opened it.
4. **Saved state and dirty drafts.** The panel shows saved state only
   (`#layer-overrides-banner`). While the Designer draft is dirty,
   `#layer-overrides-dirty-note` reads `"Your unsaved changes are not included."`
5. **Empty, error, and stale states.** When the selected layer has no saved
   local label overrides, `#layer-overrides-empty` reads
   `"No saved local label overrides on <layer>."` A stale revision (`409`) shows
   `"The saved form changed. Reload the form to see current label overrides."`,
   a non-designer refusal (`403`) shows
   `"Only designers of this app can see label overrides."`, and transient errors
   appear in `#layer-overrides-status` while **Refresh** stays enabled to retry.
   Stale async responses from an earlier layer, revision or session are ignored.
   The panel is readable at 360 pixels wide and wraps long monospace field IDs.

The requests and responses are in [web-contract.md](web-contract.md#022-field-layer-history),
[web-contract.md](web-contract.md#023-restore-inherited-field-labels) and
[web-contract.md](web-contract.md#024-saved-label-overrides-inventory).
The rules for which fields and actions are shown are in
[Shared form cores](shared-form-cores.md#field-layer-history),
[Restore an inherited field label](shared-form-cores.md#restore-an-inherited-field-label)
and [Saved label overrides inventory](shared-form-cores.md#saved-label-overrides-inventory).

## My access panel (0.25)

Every signed-in user in `DEV`, `UAT` or `PROD` can open **My access**
(`#btn-my-access`) from `#masthead-session` (placed right before **Sign out**),
on both unbound and layered apps and from any active tab (**Designer**,
**Records** or **App Admin**). The panel (`section#my-access-panel.my-access-panel`,
above `.data-tabs` inside `#view-workspace`) adds no new grants, schema changes,
SSO or AI controls; its 0.25 access inspection (`GET /api/my-access`) is strictly
read-only and writes nothing to the database or activity log, while 0.26 adds the
separate **Active sessions** subsection (`#my-sessions-section`) below
`#my-access-layers-wrap` (see
[Active sessions in My access (0.26)](#active-sessions-in-my-access-026)).

1. **Open, refresh and close.** Choosing **My access** when the panel is closed
   reveals `#my-access-panel`, sets `aria-expanded="true"` on `#btn-my-access`,
   moves focus to `h2#my-access-heading` (`tabindex="-1"`, eyebrow
   **Current session**), and fetches `GET /api/my-access` (and, from 0.26,
   `GET /api/my-sessions` independently) with the required
   `X-Formalys-Scope` header. **Refresh** (`#btn-my-access-refresh`) fetches
   fresh session access and active-session data without moving focus away. Clicking **My access**
   while open, clicking **Close** (`#btn-my-access-close`), or pressing `Escape`
   inside `#my-access-panel` (when `#my-sessions-confirm` is hidden) hides the panel, sets
   `aria-expanded="false"`, and returns focus to `#btn-my-access`.
2. **Session summary (`#my-access-summary`).** Displays the current session's
   **User**, **Application**, **Instance**, **Environment** (`DEV`, `UAT` or
   `PROD`) and human-readable **Role**: **Designer**, **App Admin**,
   **Data editor (viewer)** (a `viewer` granted record-editing access), or
   **Viewer**. No session tokens, cookies, access keys, digests, expiry times or
   other users' memberships are shown.
3. **Effective capabilities (`#my-access-capabilities`).** Lists three
   authoritative capabilities derived from the same server rules enforced on API
   requests:
   - **Record write**: **Allowed** (for a `DEV` designer or a `DEV` viewer
     granted editor access) or **Not allowed** with a plain-English reason
     (read-only `UAT`/`PROD` environment, App Admin role without record writes,
     or ungranted viewer).
   - **App Admin**: **Manage members** (`DEV` app-admin), **View members only**
     (`UAT`/`PROD` app-admin), or **Not allowed**.
   - **Designer**: **Edit form** (`DEV` designer), **Read-only history**
     (`UAT`/`PROD` designer), or **Not allowed**.
4. **Per-layer editing access (`#my-access-layers-wrap`).**
   - **Bound (layered) app (`layered: true`)**: shows the bound shared core
     (`<core.name>` `v<core.version>`) and all four layers in fixed order
     (`ISV`, `LOC`, `DEV`, `CUS`), each with an **Editable** or **Read-only**
     badge and plain-English reason:
     - **Operator CLI only** (`operator_only`, always on `ISV`),
     - **Default for DEV designer** (`designer_dev`, `DEV` layer for a `DEV`
       designer),
     - **Granted** (`granted`, `LOC` or `CUS` granted to a `DEV` designer),
     - **No layer grant** (`no_grant`, ungranted `LOC` or `CUS` for a `DEV`
       designer),
     - **Read-only environment** (`read_only_env`, designer in `UAT` or `PROD`;
       dormant layer grants are never disclosed),
     - **Designer role required** (`not_designer`, non-designer roles on `LOC`,
       `DEV` and `CUS`).
   - **Unbound app (`layered: false`)**: shows
     `"This application is not bound to a shared core; per-layer editing does not apply."`
   - A read-only footnote reminds the user:
     `"Read-only summary of your current session. Access changes require an App Admin or local operator."`
5. **Live role and grant change notice (`#my-access-changed`).** Each successful
   response is compared against the workspace's loaded state (`saved.editable`,
   `saved.is_admin`, `saved.can_write`, whether the form is bound, and when
   bound, the sorted editable layer list). If an App Admin grants or revokes
   viewer record editing, or a local operator changes layer grants or core
   bindings while the workspace is open, `#my-access-changed` (`role="status"`,
   `aria-live="polite"`) announces the drift and offers **Reload workspace**
   (`#btn-my-access-reload`). Choosing **Reload workspace** runs through the
   standard unsaved-changes confirmation (`confirmLoss(load)`), so dirty drafts
   are never overwritten silently.
6. **Draft preservation, error handling and sign-out.** Opening, refreshing,
   failing or closing **My access** never switches the active tab and never
   modifies `dirty`, `catalogDirty`, `recordDirty`, `draft`,
   `draftInheritLabels`, `catalogDraft`, `importPreview` or `csvImportPreview`.
   Session expiry or cross-tab account switches (`401` or `412`) use the
   standard draft-preserving recovery flow (`pendingDraft`) before signing out.
   Non-authentication failures (`500`, `503` or network errors) appear inside
   `#my-access-error` (`role="alert"`) while keeping any previously rendered
   content, **Refresh** and **Close** available. Late responses from an earlier
   request, closed panel or previous session are discarded, and **Sign out**
   resets and hides the panel. The panel uses no inline styles and stays
   readable at 360 pixels wide. See
   [web-contract.md](web-contract.md#025-my-access).

### Active sessions in My access (0.26)

Inside `#my-access-panel` (between `#my-access-layers-wrap` and
`.my-access-footnote`), `section#my-sessions-section.my-sessions-section`
(**Active sessions**, `h3#my-sessions-heading`) adds self-service session
inspection and revocation of **other** active sessions for every signed-in role
(`designer`, `viewer`, delegated `editor` and `app-admin`) across `DEV`, `UAT`
and `PROD` on both unbound and bound apps, while keeping web schema 9 and
`GET /api/my-access` completely unchanged.

1. **Separate scoped read (`GET /api/my-sessions`).** Opening **My access** or
   choosing **Refresh** (`#btn-my-access-refresh`) runs `loadMySessions()`
   (`GET /api/my-sessions` with required `X-Formalys-Scope`) independently of
   `loadMyAccess()` (`GET /api/my-access`). A non-authentication failure (`500`,
   `503` or network error) on one request never blocks or erases the other;
   authentication or scope failures (`401` or `412`) on either request
   intentionally reset the panel through `failure(e)` while preserving unsaved
   drafts for same-account recovery. `#my-sessions-summary` displays:
   - **Current session expires**: formatted UTC timestamp from `expires_at` plus
     human-readable remaining time from `expires_in_seconds`.
   - **Other active sessions**: `0 (only this session)`,
     `1 other active session`, or `N other active sessions` (counting only other
     unexpired sessions for the current user; expired rows are excluded without
     mutating the database or writing audit events).
   No session tokens, keys, digests, cookies, origins, row IDs, session lists or
   other accounts' sessions are returned or shown.
2. **Explicit confirmation and `POST /api/my-sessions/sign-out-others`.**
   **Sign out other sessions** (`#btn-my-sessions-revoke`, enabled when
   `other_active_sessions > 0` and no request is in flight) never sends a `POST`
   directly. Choosing it reveals `#my-sessions-confirm` (`role="region"`,
   `aria-label="Confirm sign out of other sessions"`) with `#my-sessions-confirm-text`
   stating the current count and moves focus to **Cancel**
   (`#btn-my-sessions-confirm-cancel`). Choosing **Confirm sign out**
   (`#btn-my-sessions-confirm-yes`) sends `POST /api/my-sessions/sign-out-others`
   with `{"confirm": true}` and required `X-Formalys-Scope`. The server deletes
   only **other** unexpired sessions for the current account, keeping the current
   session active, leaving every other user account untouched, and recording one
   `sessions.revoke_others` audit entry (`target: null`). On success,
   `#my-sessions-confirm` closes, `#my-sessions-summary` updates
   (`other_active_sessions` becomes `0`), and `#my-sessions-notice`
   (`role="status"`, `aria-live="polite"`) announces how many other sessions
   were signed out.
3. **Confirmation cancel, `Escape` handling and no automatic mutation retries.**
   - Choosing **Cancel** (`#btn-my-sessions-confirm-cancel`) or pressing
     `Escape` while `#my-sessions-confirm` is visible hides
     `#my-sessions-confirm` without sending any `POST`, keeps
     `#my-access-panel` open, and returns focus to `#btn-my-sessions-revoke`.
     Pressing `Escape` when `#my-sessions-confirm` is hidden closes
     `#my-access-panel` and returns focus to `#btn-my-access`.
   - While `POST /api/my-sessions/sign-out-others` is in flight, session action
     buttons and `#btn-my-access-refresh` are disabled. If the request fails
     (`500`, `503` or network error), `#my-sessions-error` (`role="alert"`)
     displays the error, preserves the last loaded `#my-sessions-summary`,
     re-enables controls, and **never retries automatically** (at most one
     `POST` is sent per explicit user confirmation).
4. **Draft preservation and stale / `401` / `412` recovery.** Opening,
   refreshing, confirming, cancelling, revoking, failing or closing never
   switches the active tab and never mutates `dirty`, `catalogDirty`,
   `recordDirty`, `draft`, `draftInheritLabels`, `catalogDraft`,
   `importPreview` or `csvImportPreview`. Sequence and `user/app` scope guards
   (`mySessionsLoadSeq`) drop late responses after refresh, revoke, panel close,
   account switch or sign-out. Any non-stale `401` (expired or revoked session)
   or `412` (cross-tab account change) delegates to `failure(e)`, preserving
   dirty Designer, Catalog, Records and JSON/CSV import drafts in `pendingDraft`
   for same-account sign-in recovery.
5. **Shared cookie tabs and access key boundaries (`.my-sessions-note`).**
   - **Shared cookie tabs**: browser tabs in the same browser profile share the
     `__Host-formalys` session cookie and therefore share your **current**
     session (`other_active_sessions` counts separate logins such as another
     browser, device or private window, and revoking other sessions keeps tabs
     sharing the current cookie signed in).
   - **Does not rotate your access key**: signing out other sessions deletes
     only those other session rows; your login access key still works until an
     App Admin (`DEV` viewer key rotation in **App Admin**) or local operator
     (`formalys-web issue`) rotates or revokes the key.

See [web-contract.md](web-contract.md#026-my-sessions) for the exact HTTP and
DOM contract.

### Corporate sign-in in My access (0.28)

**My access** shows one extra row, **Corporate sign-in**, reading **Linked** or
**Not linked**, with the hint "Sign-in still uses your Formalys key." The value
comes from `access.sso_linked` in `GET /api/my-access`. It is a read-only
boolean. It shows nothing else about the link and does not change how you sign
in. Links are managed only by the operator CLI described above.
