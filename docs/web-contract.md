# Formalys 0.5 web contract (with 0.8 reports, 0.9 CSV export, 0.10 summary, 0.11 sorting, 0.12 filter, 0.13 saved views, 0.14 CSV import, 0.15 member lifecycle and 0.16 compatible form changes)

Schema 6 adds saved views, and schema 5 added form history. Every 0.4 behavior below stays in force unless a later bullet says otherwise. Version 0.8 adds printable record reports (`GET /api/report`), version 0.9 adds `GET /api/report.csv`, version 0.10 adds `GET /api/report/summary`, version 0.11 adds `sort` and `dir` keys and version 0.12 adds the `field`, `value` and `blank` filter keys, all without a schema change or new dependency. Version 0.13 adds `GET /api/views` and `POST /api/views` with schema 6 and no new dependency. Version 0.14 adds CSV record import (`POST /api/import-csv`) with two-step preview and atomic append-only apply, keeping schema 6 (reusing `import_previews`) with no migration or new dependency. Version 0.15 adds App Admin viewer lifecycle (`POST /api/members/manage`) while keeping schema 6 (reusing `principals`, `sessions` and `import_previews`) with no migration or new dependency; `GET /api/members` and `POST /api/members` stay unchanged. Version 0.16 keeps schema 6 with no migration or new dependency: `POST /api/form` and `POST /api/restore` accept compatible field changes while records exist (see the rule in [records.md](records.md)) and still return `409` for incompatible ones. All other 0.5–0.7 routes and shapes are preserved. Version 0.29 adds the public origin grammar, `serve --listen`, `serve-proxy` and `origin-move` below. It changes no route, response shape or schema (web schema 10).

See [Records and app permissions](records.md) for record fields, transfer endpoints and permissions. Synthetic data only. Run `formalys-web COMMAND DB INSTANCE ENV ORIGIN [ARGS...]`. ENV is DEV, UAT or PROD. ORIGIN is `https://HOST` or `https://HOST:PORT`: HOST is a lowercase DNS name with at least two labels and any TLD, such as `demo.test` or `forms.example.com`. Port 443 is refused, so omit the port for 443. IP literals, uppercase letters, user information, paths, queries, fragments, trailing dots and an all-numeric last label are refused. Distinct host per environment. Commands (the core, layer and SSO operator commands are described in [web.md](web.md), [shared-form-cores.md](shared-form-cores.md) and [sso-links.md](sso-links.md))

- init creates an exclusive web database with inventory form and catalog.
- issue USER ROLE APP prints one 64 lowercase hex key to stdout. ROLE is designer, viewer or app-admin. One app per user. Reissue replaces key and invalidates sessions. In DEV, issuing a designer key for a new app also provisions its starter form and catalog. Existing offline app provisioning is retained.
- serve CERT_PEM KEY_PEM [--listen ADDR:PORT] serves HTTPS on the listen address. Without `--listen` it binds IPv4 127.0.0.1 on the ORIGIN port. `--listen` is required when the origin has no port or its port is below 1024. ADDR is an IPv4 or `[IPv6]` literal and PORT is 1024 to 65535. Any other argument is a usage error. Existing database only.
- serve-proxy [--listen ADDR:PORT] serves plain HTTP for a reverse proxy on the same host. The listen address must be loopback (`127.0.0.1` or `[::1]`), otherwise it is refused with `proxy mode listens on loopback only`. The default and the `--listen` rules are the same as for `serve`. Existing database only. The session cookie stays `Secure`, so the proxy must serve HTTPS to browsers.
- origin-move DB INSTANCE ENV ORIGIN NEW_ORIGIN changes the stored origin of an existing database. ORIGIN must match the stored origin, NEW_ORIGIN must be a valid origin and differ from it, and both are checked before the write. It rebinds `web_identity`, deletes every row in `sessions` in the same transaction and prints `{"origin_from":…,"origin_to":…,"sessions_revoked":N}`. Access keys and principals are unchanged, and the schema is unchanged. Run it only while the server is stopped: the binary does not check for a running server, but the Home launcher and the Compose entrypoint do. The mode and listen address are not changed by this command.

GET /, /app.js, /style.css, /records.css and /catalog.css are public. /catalog.css is served from web/catalog.css. No third-party resources, inline styles or scripts, or external dependencies. Every API reply is JSON, errors have an error string. POST requires exact Origin, application/json and cookie except login. No client supplied actor or app except package identity. All routes inherit the authenticated app scope, 32 KiB request limit and optional X-Formalys-Scope precondition; the studio sends that header. Existing GET /api/form and login behavior remain unchanged.

- GET /api/context public returns {"env":"DEV","instance":"demo","origin":"https://demo.test:8443"}
- POST /api/login {"key":"..."} sets secure session cookie, returns {"ok":true}.
- POST /api/logout {} clears session.
- GET /api/form authenticated returns {"user":"alice","app":"inventory","editable":true,"can_write":true,"is_admin":false,"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true}]}. Field kinds are text, number, date, checkbox, choice and reference; see [records.md](records.md).
- POST /api/form sends exactly {"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true}]} and returns updated GET shape. Only DEV designer. 409 stale revision or an incompatible field change while records exist (compatible changes are accepted from 0.16, see records.md), 403 read-only or bad origin, 401 no session, 422 invalid. Trimmed nonempty title and unique labels up to 80 Unicode characters, no controls, 1–32 fields. Choice fields require options; no options are allowed on other kinds. Total body limit 32 KiB.
- GET /api/catalog authenticated returns {"revision":1,"name":"inventory","description":"","menu":[{"id":"designer","label":"Designer"},{"id":"records","label":"Records"},{"id":"members","label":"App Admin"}]}. The menu always has these three stable IDs in any order; the UI filters members by is_admin.
- POST /api/catalog sends the complete catalog shape including revision and returns the updated GET shape with the next revision. Only a DEV designer may edit the current app's catalog metadata. The server scopes to the session app; clients never supply app. Name is 1–80 characters, description 0–300 characters, and menu labels are unique and 1–40 characters. 409 stale revision, 403 read-only or bad origin, 401 no session, 422 invalid. Total body limit 32 KiB.
- GET /api/export and POST /api/import implement the local transfer package documented in [records.md](records.md). Export returns {"format":"formalys.records.v1","app":APP,"fields":[...],"rows":[{"id":ID,"values":[...]}]}; it includes no keys or grants. Import previews and applies with single-use tokens, appends fresh rows and never gives EMU compatibility.
- GET /api/audit authenticated returns latest 50 app events {"events":[{"at":UNIX_SECONDS,"user":"alice","action":"save","target":null,"revision":2,"ok":true}]} newest first. Mutations and denials are audited without submitted field values.

- GET /api/history?page=N (0.5) returns {page,more,items:[{revision,title,user,at,restored_from}]}. Page defaults to 1 and must be a positive integer; each page holds 20 revisions, newest first. `more` is true when a further page exists. `at` is Unix seconds, `restored_from` is an integer or null, and `user` is null for the migration seed. GET /api/history?revision=N returns {revision,title,fields} for that saved revision in the same field shape as GET /api/form. Both are restricted to designers of the session app in any environment, including read-only UAT and PROD: 403 for everyone else, 404 for an absent revision, 422 for an invalid query.
- POST /api/restore (0.5) sends exactly {"revision":CURRENT,"source":OLD} and is allowed only for a DEV designer. It returns {ok:true,revision:NEW}, where NEW is CURRENT+1, and appends the source form as that next revision with restored_from set to OLD. 409 for a stale revision, a source equal to the current revision, or a field change that is incompatible with the current form while records exist (title-only and compatible restores are allowed from 0.16). 404 for a missing source, 422 for an invalid body, 403 for denied requests. The check and append are atomic. The catalog is unchanged; records keep their IDs and versions, and a compatible restore that adds fields appends `null` for those fields to every stored row of the app in the same transaction. A form.restore audit event names the source as its target, and domain denials are audited without values. Because the form revision moves, outstanding import previews stop being valid.

- GET /api/report?q=term (0.8) returns exactly {app,title,revision,fields,sort,rows:[{id,values}]} for the current saved form. `sort` is 0.11 and is described below. `q` is optional (default empty), uses the same literal substring filter as GET /api/records, and is at most 100 characters; any other query key except `sort` and `dir` (0.11) returns 422. Any authenticated app reader may call it (designer, viewer or app-admin, in DEV, UAT or PROD). The app comes from the session only, and the existing Origin/Host and X-Formalys-Scope guards apply. All matches are returned newest ID first unless `sort`/`dir` are given (0.11), read in one transaction across pages. Limits are 250 matching rows and 2 MiB of serialized JSON. On overflow the server returns 413 with no rows; it never truncates. A successful read and any domain refusal are audited as `report.read` without field values or `q`.
- GET /api/report.csv?q=term (0.9) returns the same rows, query rules, permissions, guards and limits as GET /api/report, as CSV: 200, `Content-Type: text/csv; charset=utf-8`, `Content-Disposition: attachment; filename="<app>-records-r<revision>.csv"`, plus the global no-store, nosniff and CSP headers. Body: UTF-8 BOM, RFC 4180, CRLF line endings, every cell double-quoted with inner quotes doubled. Header row is `ID` then each field label in form order; one row per record, newest ID first. Cells render as in the 0.8 report: text and number as stored, choice as its stored value, reference `#id`, boolean `Yes`/`No`, null empty. A cell or header starting with `=`, `+`, `-`, `@`, TAB or CR gets one apostrophe prefix, except a number-field cell holding a JSON number, which stays numeric (`-3` is exported as `-3`). Limits are 250 rows and 2 MiB measured on the final CSV body including the BOM. Refusals (413, 422 or other JSON error) return the normal JSON error and never a partial CSV. A successful export and domain refusals are audited as `report.export` without `q`, field values or the title.
- 0.11 sort: GET /api/records, GET /api/report and GET /api/report.csv accept optional `sort` and `dir`. `sort` is `id` or a field index as decimal digits "0".."31" that is less than the form's field count; `dir` is `asc` or `desc`. Defaults are `sort=id` and `dir=desc`. Null or missing sort values sort last in both directions, then the typed key, then id in the same direction. Any other value, out-of-range index or duplicate key returns 422. Record responses gain "sort":{"by":"id"|index,"dir":"asc"|"desc"}; report JSON gains the same key. The CSV body changes only in row order. GET /api/report/summary does not accept `sort` or `dir` and still returns 422 for them.
- GET /api/report/summary?q=term (0.10) returns exactly {app,title,revision,total,fields:[{index,label,kind,counts:[{value,count}]}]} for the current saved form. It uses the same `q` rules, readers (designer, viewer or app-admin in DEV, UAT or PROD), session app, Origin/Host and X-Formalys-Scope guards and single read transaction as GET /api/report. `total` counts every matching record and is not capped at 250. `fields` lists only choice and checkbox fields in form order; `index` is the position in form.fields. Choice counts give one entry per option in option order, zero counts included, then {value:null,count} for blank when any. Checkbox counts give {value:true,count} and {value:false,count}, then the null entry when any. Values not in the current options are counted in one {value:"(other)",count} entry placed before null, only when non-zero. A form with no choice or checkbox field returns fields:[] with the total. More than 10000 matching records return 413 {error} and nothing else, never a partial summary. A success and domain refusals (422, 413) are audited as report.summary without q, values, labels or the title.
- 0.12 filter: GET /api/records, GET /api/report, GET /api/report.csv and GET /api/report/summary accept optional `field`, `value` and `blank`. `field` is a zero-based index in decimal digits with no sign and no leading zero except "0", below the form's field count, and must name a choice or checkbox field. Exactly one of `value` or `blank=true` must accompany it. A choice `value` must equal one of the field's current options exactly, case-sensitive; a checkbox `value` is `true` or `false`; `blank=true` matches null or a missing value. The filter is ANDed with `q`, and the summary still rejects `sort` and `dir`. A field of any other kind returns 422 "invalid filter", and so does every other filter violation: an unknown option, an empty value, `value` or `blank` without `field`, both together, or a duplicate key. Responses gain "filter": null or {"field":i,"value":TEXT|true|false} or {"field":i,"blank":true}; the summary counts are computed within the filtered set. The filter is not logged in audit events, and with no filter keys every response is unchanged except the added "filter":null key.
- 0.13 saved views (table `saved_views`, schema 6): GET /api/views returns {"views":[{"id":N,"name":"...","q":"...","sort":{"by":"id"|index,"dir":"asc"|"desc"},"filter":null|{"field":i,"value":TEXT|true|false}|{"field":i,"blank":true},"revision":R,"valid":true|false}]} ordered by name case-insensitively, then id, for the session app. Any authenticated app reader (designer, viewer or app-admin) may call it in DEV, UAT or PROD. Any query key returns 422. POST /api/views sends exactly {"op":"create","name":"...","q":"...","sort":{"by":"id"|index,"dir":"asc"|"desc"},"filter":null|{"field":i,"value":TEXT|true|false}|{"field":i,"blank":true}} or {"op":"delete","id":N}. Unknown keys are rejected. Only a DEV designer may create or delete a view; other callers get 403. Name is the exact string sent, with no leading or trailing spaces, 1–60 characters and no control characters, and is unique per app case-insensitively (409 "view name already exists"). q follows the search rules (at most 100 characters, no controls). sort and filter follow the 0.11 and 0.12 rules and are validated against the current saved form with the same code, otherwise 422. At most 20 views per app (409 "too many views"). Create stores the current form revision and the session user and returns {"ok":true,"id":N}. Delete returns {"ok":true}; an id outside the session app returns 404. valid is true only while the stored q, sort and filter still pass these rules against the current saved form, for example after a form change. Applying a view is client side: the UI sends the stored q, sort and filter on the existing records and report requests, with no new server path. Views are not included in GET /api/export or POST /api/import in 0.13. Form history restore does not change views. create and delete are audited as view.create and view.delete on success and on domain refusals, with the view id (or null) as target and the current revision, and never with the name, q or filter values.
- 0.13 UI hooks: the Records toolbar has select#records-view, whose first option is "All records" and whose other options are the views by name (invalid views read "<name> (needs update)" and are disabled). A DEV designer also gets a **Save view** control that opens an inline form with input#view-name (maxlength 60), **Save** and **Cancel**, and a **Delete view** control that is enabled only while a view is selected. The report meta line gains a **View** row showing the name or "None".
- 0.14 CSV record import (`POST /api/import-csv`, schema stays 6, reuses `import_previews`): sends exact JSON `{"csv":STRING}` or `{"csv":STRING,"token":null|STRING}` (`deny_unknown_fields`), under the existing POST `Origin`, `application/json`, session cookie, `X-Formalys-Scope` (`412` on mismatch) and 32 KiB body guards (`401` without session). Permissions match `POST /api/import` (`DEV` designer or `DEV` viewer granted `editor=1`; ungranted viewers, app-admins without editor grant, `UAT` and `PROD` return `403 "permission denied"`). `csv.len() > 24_000` UTF-8 bytes returns `413 "csv import is larger than 24000 bytes"`. The RFC 4180 parser strips an optional leading UTF-8 BOM (`\u{feff}`), accepts `CRLF` (`\r\n`) and `LF` (`\n`) with an optional trailing newline, and supports double-quoted fields with `""` escapes and embedded commas or newlines; an unclosed quote or non-comma/non-newline character after a closing quote returns `422 "invalid csv syntax"`. Data row count must be 1–100 (`0` rows -> `422 "csv has no records"`; `> 100` rows -> `422 "csv import is limited to 100 rows"`), and every data row must match the header column count (`422 "csv row column count mismatch"`). The header row (first row) must match `form.fields` labels in exact order, case-sensitively, either `[label0, label1, ...]` or `["ID", label0, label1, ...]` (when leading `"ID"` is present and remaining labels match `form.fields`, the `"ID"` column is ignored so 0.9 `GET /api/report.csv` exports re-import cleanly); otherwise `422 "csv headers do not match form fields"`. Cell conversion per `field.kind`: empty `""` -> `null`; non-empty `text`, `date` and `choice` -> JSON string `cell`; `number` trims and parses a finite `f64` JSON number (`422 "invalid number in csv"` otherwise); `checkbox` trims case-insensitively `"yes"|"true"|"1"` -> `true` and `"no"|"false"|"0"` -> `false` (`422 "invalid checkbox in csv"` otherwise); `reference` strips an optional leading `#` (so `#42` round-trips) and parses a positive `i64` (`> 0`, else `422 "invalid reference in csv"`) that must exist in `records` for the session app (`422 "referenced record does not exist"`). Every converted row must pass `validation::valid(form, &values)` before anything is written (`422 "csv row failed form validation"` otherwise), and error messages never echo raw cell values or CSV text. Preview (`token` omitted or `null`) validates all rows and references, prunes expired `import_previews` rows for the user/app, stores `digest("csv:" + canonical_rows_json)` in `import_previews` with a 600-second TTL (`"csv:"` domain-separates CSV tokens from JSON `POST /api/import` tokens so cross-replay always fails), and returns `{"token":STRING,"count":N,"revision":R,"ignored_id_column":true|false}`. Apply (`token` is a string) consumes the exact `(user, digest(token), app, digest("csv:" + canonical_rows_json), form.revision, expires > unixepoch())` entry from `import_previews` (else `409 "preview expired or changed, preview again"`), re-validates all rows and references inside the same `IMMEDIATE` transaction, appends all `N` new records (`version = 1`) atomically without modifying existing records, and returns `{"ok":true,"imported":N,"revision":R}`. Preview and apply are audited on both success and domain refusals as `"record.import_csv.preview"` (`token` is `None`) and `"record.import_csv.apply"` (`token` is `Some`) with `target: null` and `revision: form.revision`, never logging CSV contents, filenames, headers or cell values.
- 0.14 UI hooks: inside `.transfer-panel` (only when `can_write` is true, right after the JSON import controls), `.csv-import-controls` renders `input[type=file][accept=".csv,text/csv"][aria-label="Import records CSV"]`, **Preview CSV import**, inline `.csv-import-error[role=alert]` (empty when hidden, plain `textContent` on client or 409/413/422 errors), and `.csv-import-preview` showing `"CSV ready: N records to add"` (plus `" (ID column ignored)"` when `ignored_id_column` is true), **Apply CSV import** (`btn-primary`) and **Cancel CSV import** (`btn-secondary`).
- 0.15 App Admin viewer lifecycle (`POST /api/members/manage`, schema stays 6, reuses `principals` / `sessions` / `import_previews`): JSON body uses `#[serde(tag = "op", rename_all = "snake_case")]` with `deny_unknown_fields`, under the existing POST `Origin`, `application/json`, session cookie, `X-Formalys-Scope` (`412` on mismatch) and 32 KiB body guards (`401` without session). Global `/api/*` responses already send `Cache-Control: no-store`. Only a DEV app-admin (`self.admin && self.dev`) may call it; designers, viewers, editor-viewers and UAT/PROD app-admins return `403 "permission denied"`. Operations: (1) `{"op":"create","user":STRING,"editor":bool}` — `user` must pass `formalys::validate_identifier` (`[a-z][a-z0-9_-]{0,47}`, else `422 "invalid user identifier"`); `user == self.user` returns `403`; `SELECT COUNT(*) FROM principals WHERE app=?` `>= 50` returns `409 "too many app members"`; if `user` exists in `principals` in this app or any other app returns `409 "user name is not available"` (generic, no cross-app leak); inserts `principals(user, role, app, digest, app_admin, editor) VALUES (?, 'viewer', ?, ?, 0, ?)` with fresh `db::random()?` digest; returns `{"ok":true,"user":user,"key":key}` once (key never stored plaintext or logged); audit `action = "member.create"`, `target = Some(user)` when valid else null, `revision = form.revision`. (2) `{"op":"rotate","user":STRING}` — same identifier validation; target must be `user != self.user`, `app = self.app`, `role = 'viewer'`, `app_admin = 0` else `403`; in one `IMMEDIATE` transaction fresh digest via `db::random()?`, `UPDATE principals SET digest=? WHERE user=? AND app=? AND role='viewer' AND app_admin=0`, and `DELETE FROM sessions WHERE user=?`; returns `{"ok":true,"user":user,"key":key}`; audit `"member.rotate_key"`. (3) `{"op":"remove","user":STRING}` — same target rules; in one `IMMEDIATE` transaction verify viewer exists else `403`, then `DELETE FROM sessions WHERE user=?`, `DELETE FROM import_previews WHERE user=?`, `DELETE FROM principals WHERE user=? AND app=? AND role='viewer' AND app_admin=0`; returns `{"ok":true,"user":user}`; audit `"member.remove"`. Unknown `op`, missing/extra fields or invalid JSON return `422 "invalid member management request"` (audited `"member.manage"` with `ok: false`). Success and domain audits for create/rotate/remove use the target username when valid, `revision = form.revision`, and NEVER log any issued key string.
- 0.15 UI hooks: when `GET /api/members` returns `manageable: true`, the App Admin pane shows `.member-create-form` (standalone, not nested in another `<form>`) with `input#member-user.text-input` (maxlength 48), `input#member-editor[type=checkbox]` ("Allow record editing"), submit **Add viewer**, and `.member-error[role=alert]` (plain `textContent`, hidden when empty). Viewer rows (`m.role === "viewer"` only) add `.member-row-actions` with **Rotate key** and **Remove** beside Grant/Revoke editing; designer and app-admin rows never get these buttons. `#confirm-bar` confirms rotate (`Active sessions will be signed out.`) and remove. While `issuedMemberKey` is set, `.member-key-box[role=status]` at the top shows username, created/rotated label, one-time key in `code.member-key-value` via `textContent`, optional **Copy key** when `navigator.clipboard?.writeText` exists, and **Dismiss**; cleared on sign-out, leaving the members tab or app change, never `localStorage`. When `manageable: false`, hide create form, rotate, remove and key banner.

Public page must let users sign in/out, see ENV and origin, read and restore form history (designers and DEV restore only), edit catalog settings in Designer, add, edit, remove and reorder fields including choice options and reference pickers, preview and save, recover from stale revisions without silent overwrite, display read-only forms, and use Records for export/import transfer with preview and confirmation. Designer uses CSS hooks .catalog-panel .catalog-form .menu-row .catalog-description .history-panel .history-list .history-row .history-compare .history-actions .history-changed; record controls use .choice-options .reference-picker; transfer uses .transfer-panel .transfer-actions .csv-import-controls .csv-import-preview .csv-import-error. The 0.8 report uses section#record-report.report-panel (a direct body child outside the workspace, hidden when closed) with hooks .report-actions .report-meta .report-scroll .report-table .report-empty; the 0.9 CSV button is button#btn-report-csv inside .report-actions; the body gets class report-open only while the report is open. The 0.10 summary is section.report-summary[aria-labelledby] inside the report panel, above the table, with h2.summary-heading, p.summary-total, div.summary-field per field (h3.summary-label and svg.summary-bars[role=img][aria-label] holding g.summary-bar with rect.summary-track and rect.summary-fill), ul.summary-legend > li.summary-item with span.summary-value and span.summary-count, summary-item--muted and summary-fill--muted for Blank and Other, and p.summary-error. There is no summary section when the form has no summary fields. Report preview and print are in-page only: no local storage, external service or popup. Do not store keys or sessions in JS storage.

The 0.11 sort controls are `button.sort-button` inside each `th` of the Records and report tables, and `th` carries `aria-sort` set to `ascending`, `descending` or `none`. The 0.12 summary filter controls are `button.summary-filter` inside each `li.summary-item` (not on **Other**), with `aria-pressed` set to `true` on the active value; the Records toolbar shows `div.records-filter` with its clear button while a filter is active.

The studio sends an additional X-Formalys-Scope header containing the previously displayed user/app pair. A mismatch returns 412 to protect a draft when another tab switches accounts. This optional precondition cannot grant access. The authenticated cookie always determines the actual user and app. The ninth concurrent login for one user revokes their oldest session. Field labels are compared case-insensitively for duplicates.

## 0.17 field identities

In 0.17 on schema 7, every form field carries a server-generated durable `id` in the `isv.*` namespace, which clients echo when saving an existing field. Record values and saved-view field references are stored by ID, and the API keeps positional `values` in current field order. Reorder and optional insertion are allowed while records exist. See [stable-field-ids.md](stable-field-ids.md).

## 0.18 shared ISV cores and app layers

Schema 8 adds versioned definitions and per-app bindings and overlays.
`GET /api/form` remains the effective form used by Records, reports and
transfer. A bound form also returns `layers`, including the core identifier,
version, a field-ID-to-owner map, and the layers the current designer can
edit. A Designer request can select the form through one layer using
`GET /api/form?layer=DEV` or another layer name from
`ISV`, `LOC`, `DEV`, and `CUS`.

A bound form saves through `POST /api/form?layer=DEV` (or another authorized
layer). The request carries the existing form shape and current revision.
The server checks the session's app, role, environment, layer permission,
and revision. Bound apps use this scoped save instead of the legacy save
and restore paths. See [Shared form cores and app layers](shared-form-cores.md).

## 0.20 core change review

`POST /api/core-review` is read only. Only an editable DEV designer of the bound
app may call it. The app comes from the session. The request must include
`X-Formalys-Scope`; without it the server returns `400 "scope required"`.

- Body `{}` lists the installed versions. It returns
  `{core,current_version,versions}`.
- Body `{"version":N}` assesses one installed version. A safe move and a blocked
  move both return HTTP 200 with `{core,current_version,versions,impact?,assessment}`.

`assessment` is `{version,from_version,app_revision,direction,outcome,blockers,layers}`:

- `direction` is `upgrade`, `rollback` or `unchanged`.
- `outcome` is `safe`, `blocked` or `unchanged`. A blocked outcome has at least
  one blocker.
- `blockers` lists every finding in the same order the operator check walks the
  fields. The first finding is the one `core-change-preview` refuses with.
- `layers` has one entry for each overlay LOC, DEV or CUS:
  `{layer,fields,patches,touched,conflict}`. `fields` counts the fields the
  layer adds, `patches` counts the lower-layer fields it changes, `touched` lists field
  IDs, and `conflict` is true when a `layer_conflict` blocker names the layer.
  A core change always keeps overlays.

Each finding is `{code,message,field?,label?,option?,layer?,records?,views?}`.
Absent keys are omitted, not sent as `null`. `message` is the exact text of the
409 that the operator command refuses with. Codes:

- `layer_conflict`: `message` is the layer clash reason. `layer` names the layer.
  `field` or `label` is set when the clash names one. A clash on a field the
  app already publishes also carries that field's `label`.
- `removed_field_has_values`: `field`, `label`, `records` (count).
- `removed_field_in_view`: `field`, `label`, `views` (count).
- `type_changed`: `field`, `label`.
- `removed_option_stored`: `field`, `label`, `option`, `records` (count).
- `removed_option_in_view`: `field`, `label`, `option`, `views` (count).
- `required_missing`: `field`, `label`, `records` (count).

`records` and `views` count only this app's rows. `impact` is present whenever the
stack composes, including a move blocked by stranding. It is absent on a layer
conflict. When `outcome` is `safe`, `impact` equals the `core-change-preview`
impact for the same state.

Field IDs, labels and option strings come from form definitions. The response never
includes record values, saved-view names, queries or owners, other apps' data,
member names, tokens or change preview data. The request writes nothing: no audit
events, change previews, bindings, forms, records or views. The review runs in
the existing read transaction.

Errors are unchanged: `401` without a session, `403` for a non-editable or
non-DEV designer or a denied scope, `404` for an unknown version, `412` for a
scope mismatch, `422` for an invalid body, the existing not-bound error for an
app with no core binding, and an error for a storage failure (5xx).

## 0.22 field layer history

`GET /api/field-provenance?layer=L&field=ID` is read only and designer only. It
returns how one field was defined and changed through the layers up to `L`, and
the effective result at `L`. The app comes from the session. The field is looked
up only in that app's form. The request must include `X-Formalys-Scope`; without
it the server returns `400 "scope required"`. A mismatch returns `412`.

- `layer` is one of `ISV`, `LOC`, `DEV` or `CUS`. `field` is the stable field ID,
  1 to 200 bytes. Any other query key, a missing key, an unknown layer or an empty
  or overlong field returns `422 "invalid query"`.
- Only `GET` (and the matching `HEAD`) is routed; other methods get 405. The optional `X-Formalys-Form-Revision` header
  is checked when present. A value that differs from the saved revision returns
  `409 "form changed, reload to see provenance"`.
- Only a `designer` role may call it, in any environment: `DEV`, `UAT` or `PROD`.
  For a bound app, `GET /api/form` adds `"history": true` to its `layers` object
  for a designer session and `false` otherwise; the Designer shows the
  **Layer history** button only when it is `true`.
  Other roles return `403`.
- An app with no core binding returns `409 "form is not layered"`.
- A field that is not present through `L` returns `404 "unknown field"`. The
  message is the same whether the ID never existed, belongs to another app, or is
  added by a layer above `L`.

The response is deterministic and describes the saved state only:

```json
{
  "app": "inventory",
  "core": "asset",
  "effective": {
    "kind": "choice",
    "label": "Condition",
    "label_layer": "CUS",
    "options": [
      {
        "layer": "ISV",
        "value": "New"
      },
      {
        "layer": "ISV",
        "value": "Used"
      },
      {
        "layer": "LOC",
        "value": "Refurbished"
      }
    ],
    "required": true
  },
  "field": {
    "id": "isv.asset.status",
    "kind": "choice",
    "owner": "ISV",
    "required": true
  },
  "inherited_label": {
    "label": "Estado",
    "layer": "LOC"
  },
  "ok": true,
  "revision": 7,
  "saved_state": true,
  "steps": [
    {
      "contribution": "defined",
      "defined": {
        "kind": "choice",
        "label": "Status",
        "options": [
          "New",
          "Used"
        ],
        "required": true
      },
      "label_override": null,
      "layer": "ISV",
      "options_already_present": [],
      "options_appended": [],
      "result": {
        "label": "Status",
        "options": [
          "New",
          "Used"
        ]
      }
    },
    {
      "contribution": "patched",
      "label_override": "Estado",
      "layer": "LOC",
      "options_already_present": [],
      "options_appended": [
        "Refurbished"
      ],
      "result": {
        "label": "Estado",
        "options": [
          "New",
          "Used",
          "Refurbished"
        ]
      }
    },
    {
      "contribution": "none",
      "label_override": null,
      "layer": "DEV",
      "options_already_present": [],
      "options_appended": [],
      "result": {
        "label": "Estado",
        "options": [
          "New",
          "Used",
          "Refurbished"
        ]
      }
    },
    {
      "contribution": "patched",
      "label_override": "Condition",
      "layer": "CUS",
      "options_already_present": [
        "Used"
      ],
      "options_appended": [],
      "result": {
        "label": "Condition",
        "options": [
          "New",
          "Used",
          "Refurbished"
        ]
      }
    }
  ],
  "through": "CUS",
  "version": 2
}
```

- `steps` has one entry per layer from the field's owner up to and including `through`.
  Layers below the owner and above `through` are omitted. The owner step is the only
  one with `contribution:"defined"` and a `defined` object; its `label_override`,
  `options_appended` and `options_already_present` are `null`, `[]` and `[]`.
  Higher steps are `patched` when that layer's overlay patches the field, otherwise
  `none`.
- `options_appended` lists patch options that the step adds. `options_already_present`
  lists patch options that a lower step already supplies. Those are kept by composition
  and not duplicated.
- `result` for each step is the field in the view through that step's layer, using the
  existing composition and published order. `effective` is the field in the view through
  `through`. Each `effective.options[].layer` is the first step whose result contains
  that option. `label_layer` is the last step that set the label.
- `inherited_label` (0.23) is `{"label": "...", "layer": "..."}` when `owner < through`
  (giving the label composed from `owner..through` strictly below `through` and the last
  layer `< through` that set it), or `null` when `owner == through`. Its calculation
  and response are strictly bounded by `through`.
- For a non-choice field, `options` is `null` in `defined`, `result` and `effective`,
  and the option lists are empty.
- `saved_state` is always `true`, and `revision` is the saved revision. Drafts never
  reach the server.
- The response never contains record values, saved views, member names, overlays of
  other fields, the app title or tokens.

The request writes nothing. It makes no audit event, no change to any table, and the
read transaction commits nothing. Denied calls (`403`, `404`, `409`) also write nothing.

## 0.23 restore inherited field labels

Version 0.23 keeps web schema 9 with no database migration and adds no new role,
permission or grant.

- **`GET /api/field-provenance?layer=L&field=ID` (`inherited_label`)**: adds top-level
  `"inherited_label"`. When `owner < through` (the field is defined in a layer strictly
  below `through`), `"inherited_label"` is `{"label": "<label>", "layer": "<layer>"}`,
  where `label` is the label composed from layers `owner..through` (strictly below
  `through`) and `layer` is the last layer `< through` that set it. When
  `owner == through` (the field is defined at `through`), `"inherited_label"` is `null`.
  The inherited-label calculation and response are strictly bounded by `through`,
  preserving zero hidden-layer disclosure, and the endpoint remains strictly read-only
  with all 0.22 guards, status codes and no-write guarantees unchanged.
- **`POST /api/form?layer=L` (`inherit_labels`)**: the scoped layer-save JSON body
  (`deny_unknown_fields`) accepts an optional `"inherit_labels": ["<field_id>", ...]`
  array alongside `revision`, `title` and `fields`:

  ```json
  {
    "revision": 7,
    "title": "Inventory",
    "fields": [
      {
        "id": "isv.asset.status",
        "label": "Estado",
        "kind": "choice",
        "required": true,
        "options": ["New", "Used", "Refurbished"]
      }
    ],
    "inherit_labels": ["isv.asset.status"]
  }
  ```

  When `inherit_labels` is omitted or empty, behavior is identical to 0.22. When
  `inherit_labels` is non-empty, a successful `POST /api/form?layer=L` returns the view
  through `L` (omitting higher-layer fields, owners and label overrides, preserving
  zero hidden-layer disclosure).
  - **Permissions and route guards**: only an authorized `DEV` layer editor may save
    (`DEV` environment, `designer` role, and `L` included in `layers::editable`); any
    other caller (viewers, app-admins, ungranted layers, `UAT` or `PROD`) receives
    `403 "read-only form"` and records a denied `layer.save` audit event. Unbound or
    legacy `POST /api/form` (without `?layer=L`) parses the strict `Form` body and
    rejects `inherit_labels` with `422 "check title, labels and field types"`. Calling
    `POST /api/form?layer=L` on an unbound app still returns `409 "form is not layered"`.
    Standard form validation (`422 "check title, labels and field types"`) and revision
    matching (`409 "form changed, reload before saving"`) run before layer editing.
  - **`inherit_labels` validation (checked before mutating patches)**:
    - An empty ID, an ID over 200 bytes, a duplicate ID in `inherit_labels`, an unknown
      ID, another app's ID, or a field owned by a layer above `L` (looked up only in the
      view through `L`, never revealing higher-layer fields) all return the identical
      `422 "unknown or duplicate field id"`.
    - A field owned by the saving layer itself (`owner == L`) returns
      `422 "only lower-layer fields can inherit labels"`.
    - For each lower-layer field (`owner < L`) named in `inherit_labels`, its posted
      `label` in `fields` must equal the inherited label from below `L`; otherwise the
      server returns `422 "inherited field label must match the inherited label"`.
  - **Clearing, preservation, and propagation**: for each named lower-layer field, `L`'s
    `patch.label` is cleared (even for a redundant override where `patch.label` already
    equaled the lower-layer label, or where a higher layer such as `CUS` overrides the
    label to the same text), while `patch.options` is preserved (unless the same save
    also updates `L`'s options under existing rules). If both `patch.label` and
    `patch.options` are empty, the field's entry is removed from `overlay.patches`.
    Other fields' patches, higher layers' overlays, stable field IDs, field and option
    ordering, existing records (`evolves`), and unrelated edits in the same save (title,
    other labels, choice options, new optional fields) are preserved. Because
    `patch.label` is removed, future lower-layer label renames (such as `LOC`) and `ISV`
    core upgrades propagate through `L`.
  - **Composition conflicts and audit**: full-stack composition (`ISV`, `LOC`, `DEV`,
    `CUS`) still enforces case-insensitive label uniqueness and form limits at every
    layer; if reverting causes a collision at `L` or a higher layer, the save returns
    `409 "label collision between layers"` (or `409 "composed form exceeds a title,
    label, option or field limit"`) and rolls back. Both successful saves and domain
    refusals record a `layer.save` audit event with `target` set to `L` and no field
    values.
- **0.23 UI hooks**: in `#field-provenance-panel`, when `inherited_label` is non-null,
  the panel shows `Inherited label` as `<label> (from <layer>)` for any designer viewing
  layer history. When the session can edit `designerLayer` (`DEV` designer with
  `designerLayer` in `layers.editable`), `through === designerLayer`, `inherited_label`
  is non-null, and the `through` step in `steps` has a non-null `label_override`, the
  panel renders `button.field-inherit-label-btn[type=button]`
  (`aria-label="Use inherited label for <field>"`) with text **Use inherited label**.
  Clicking it updates the in-memory draft only (no network request): it sets the draft
  field's `label` to `inherited_label.label`, adds the field ID to the pending inherit
  set, marks the draft dirty (including redundant overrides), shows `.field-inherit-note`
  (**Inheriting label on save**) on the field card, disables `.field-inherit-label-btn`
  as **Inheriting label on save**, and shows `"Will revert to inherited label on save."`.
  Typing in that field's label input cancels the pending inheritance for that field and
  clears `.field-inherit-note`. **Save revision** (`#btn-save`) sends `inherit_labels`
  on `POST /api/form?layer=<designerLayer>` only when the form is bound and at least one
  field is pending inheritance. **Keep draft for review** (`#btn-conflict-rebase`)
  preserves pending `inherit_labels` for fields still in the draft; adopt/reload, layer
  switch, form switch, successful save and sign-out clear the pending set, with
  dirty-draft loss confirmation where applicable. Stale provenance responses from an
  earlier layer, revision, field or session are ignored.

## 0.24 saved label overrides inventory

Version 0.24 keeps web schema 9 with no database migration and adds no new role,
permission or grant.

`GET /api/layer-label-overrides?layer=L` is strictly read-only and designer-only.
In one scoped read transaction (avoiding per-field `/api/field-provenance` N+1
requests), it returns every saved local field label override on layer `L` for
the authenticated session app's bound form.

- **Query and method**: `layer` is required and must be one of `ISV`, `LOC`,
  `DEV` or `CUS` (`deny_unknown_fields`). A missing `layer`, an unknown layer
  name, or any extra or duplicate query parameter returns `422 "invalid query"`.
  Only `GET` (and the matching `HEAD`) is routed; other methods return `405`.
- **Headers and guards**:
  - `X-Formalys-Scope` is required: omitting it returns `400 "scope required"`,
    an invalid or duplicate header returns `400 "invalid scope"`, and a value
    that does not match `<user>/<app>` returns `412 "session changed"`.
  - `X-Formalys-Form-Revision` is optional: when present, it must be a positive
    integer (`400 "invalid form revision"` otherwise), and a value that differs
    from the saved `form.revision` returns
    `409 "form changed, reload to see label overrides"`.
  - Standard session cookie authentication (`401` without a valid session) and
    Host/Origin guards apply.
- **Role and binding**:
  - Only a `designer` of the session app may call the endpoint, in `DEV`, `UAT`
    or `PROD` (even when the form or selected layer is read-only). `viewer`
    (with or without `editor`) and `app-admin` callers receive
    `403 "permission denied"`.
  - An app that is not bound to a shared core returns
    `409 "form is not layered"`.
- **Semantics and zero higher-layer disclosure**:
  - Composes `through = stack.view(L, published)` using only layers `<= L`;
    overlays and fields from any layer strictly above `L` (`> L`) are never
    inspected or disclosed.
  - Iterates `through.fields` in published view order (matching the Designer
    field list):
    - **Excludes owner definitions**: fields with `owner == L` are skipped, so
      `layer=ISV` always returns `"overrides": []`.
    - **Excludes options-only patches and unpatched fields**: when
      `stack.patch(L, id)` has no `label` (`None`), the field is skipped even
      when `options` is non-empty.
    - **Includes all explicit label overrides on `L`**: every lower-layer field
      (`owner < L`) whose patch on `L` sets `Some(current_label)` is returned,
      including **redundant explicit overrides** where
      `current_label == inherited_label.label` (`"redundant": true`).
    - Computes `inherited_label` strictly from layers `owner..L`
      (`owner <= l < L`, never touching `> L`): `label` is the label composed
      immediately below `L`, and `layer` is the last layer `< L` (`owner` or a
      lower overlay) that set it.
    - Sets `redundant` to `current_label == inherited_label.label`.

The response (`200 OK`) is deterministic and describes saved state only:

```json
{
  "app": "helpdesk",
  "core": "ticket",
  "layer": "DEV",
  "ok": true,
  "overrides": [
    {
      "current_label": "Issue Summary",
      "field": {
        "id": "isv.ticket.subject",
        "kind": "text",
        "owner": "ISV",
        "required": true
      },
      "inherited_label": {
        "label": "Ticket Subject",
        "layer": "LOC"
      },
      "redundant": false
    }
  ],
  "revision": 4,
  "saved_state": true,
  "version": 1
}
```

- When `L` has no saved local label overrides, `"overrides"` is `[]`.
- `saved_state` is always `true`, and `revision` is the saved form revision.
  Drafts never reach the server.
- The response never contains record values, saved views, member names, other
  apps' data, higher-layer fields or overlays, the app title or tokens.
- The request is strictly read-only: it writes nothing to any table and records
  zero audit events on both `200` and refusals (`400`, `401`, `403`, `409`,
  `412`, `422`).
- **0.24 UI hooks**:
  - `request()` sends `X-Formalys-Form-Revision: String(saved.revision)` on
    `layer-label-overrides?...` alongside `field-provenance?...`.
  - Inside `.editor-pane`,
    `section#layer-label-overrides-panel.layer-overrides-panel[aria-labelledby="layer-overrides-heading"]`
    is shown when `formIsBound()` and hidden and reset for unbound forms, on
    sign-out or when switching apps. It contains `h2#layer-overrides-heading`
    (**Saved label overrides**), count badge
    `span#layer-overrides-count.count-badge`,
    `button#btn-layer-overrides-refresh[type=button]` (**Refresh**),
    `p#layer-overrides-status[role=status][aria-live=polite]`,
    `p#layer-overrides-error.inline-error[role=alert]`,
    `p#layer-overrides-banner`, `p#layer-overrides-dirty-note`,
    `p#layer-overrides-empty`, and
    `ol#layer-overrides-list[aria-label="Saved local label overrides"]`.
  - The panel fetches `GET /api/layer-label-overrides?layer=<designerLayer>`
    once when `switchDesignerLayer()` loads a layer on a bound form, after save,
    reload, or conflict adopt/rebase, and on **Refresh** (never calling
    `/api/field-provenance` per field). Responses or errors from an earlier
    request sequence or mismatched `user/app/revision/designerLayer` scope are
    discarded.
  - Strictly read-only with no bulk write controls: loading, refreshing, or
    opening history from the panel never mutates `draft`, `dirty` or
    `draftInheritLabels` and never triggers `confirmLoss`. When `dirty` is true
    and data is rendered, `#layer-overrides-dirty-note` displays
    `"Your unsaved changes are not included."` Rows whose `field.id` is in
    `draftInheritLabels` update in place to show `"Inheriting label on save"`
    without re-fetching.
  - Each item in `#layer-overrides-list` displays `current_label` (plus
    `"Matches inherited"` when `redundant` is true, and
    `"Inheriting label on save"` when staged in `draftInheritLabels`),
    `Inherited: <inherited_label.label> (from <inherited_label.layer>)`,
    monospace `<field.id>`, `Owner: <field.owner>`, and
    `button.layer-override-history-btn[type=button]` (text **Layer history**,
    `aria-label="Layer history for <current_label>"`,
    `data-field-id="<field.id>"`). Clicking it calls `openFieldProvenance()` for
    that field while keeping `draft` and `draftInheritLabels` intact, and
    `closeFieldProvenance()` preserves focus return by `data-field-id`.
  - Empty `overrides` shows `"No saved local label overrides on <layer>."` in
    `#layer-overrides-empty`. `401` and `412` delegate to `failure(e)`; `409`
    shows `"The saved form changed. Reload the form to see current label overrides."`;
    `403` shows `"Only designers of this app can see label overrides."`; other
    errors show `e.message || "Could not load label overrides."` with
    **Refresh** kept enabled for retry.

## 0.25 my access

Version 0.25 keeps web schema 9 with no database migration and adds no new
roles, permissions, grants, member-management endpoints, login/cookie changes,
SSO or AI behavior.

`GET /api/my-access` is a strictly read-only, current-session self-service
inspection endpoint returning the authenticated caller's session identity, role,
effective studio capabilities and per-layer editing access.

- **Method and query string**:
  - `GET` only: `HEAD`, `POST`, and all other non-`GET` methods return
    `405 {"error": "method not allowed"}` with `Allow: GET` (after Host/Origin
    checks).
  - Query string is forbidden: any query string (`uri.query().is_some()`,
    including a bare `?` or parameters such as `?user=alice`, `?app=other`,
    `?env=DEV` or `?layer=DEV`) returns `422 {"error": "invalid query"}`. The
    endpoint inspects the authenticated session only and accepts no target
    `user`, `app`, `env` or `layer` input.
- **Authentication and headers**:
  - Requires a valid `__Host-formalys` session cookie:
    - Missing, unknown, expired, or logged-out cookie →
      `401 {"error": "sign in required"}`
    - Malformed (non-64-char) or duplicate cookie →
      `401 {"error": "invalid session"}`
  - `X-Formalys-Scope` is **required** (same enforcement as `/api/core-review`,
    `/api/field-provenance` and `/api/layer-label-overrides`):
    - Missing header → `400 {"error": "scope required"}`
    - Duplicate, non-UTF-8, or malformed `<user>/<app>` header (where either
      side fails identifier validation) → `400 {"error": "invalid scope"}`
    - Well-formed `<user>/<app>` that does not match the current session →
      `412 {"error": "session changed"}`
  - `X-Formalys-Form-Revision` is optional and not required: if sent with a
    malformed value, global header validation returns
    `400 {"error": "invalid form revision"}`; a valid positive integer does not
    fail `GET /api/my-access` when the form revision advances because session
    access inspection is not revision-locked.
  - Standard `/api/*` response headers apply (`Cache-Control: no-store`,
    `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, and CSP).
- **Roles, environments and authoritative capability computation**:
  - Open to **all** authenticated roles (`designer`, `viewer`, `viewer` with
    `editor=1`, and `app-admin`) across **all** environments (`DEV`, `UAT` and
    `PROD`) on both **unbound** and **bound (layered)** apps.
  - Derives capabilities through the single shared `Capabilities` helper used by
    `db::scoped` authorization enforcement, guaranteeing zero drift between
    reported and enforced permissions:
    - `role`: `"app-admin"` when `app_admin` is true, otherwise the principal's
      stored role (`"designer"` or `"viewer"`).
    - `editor`: `true` only when `!app_admin && role == "viewer"` and the
      principal has `editor=1`; `false` otherwise.
    - `app_admin`: boolean `app_admin` flag on the principal.
    - `access.designer_edit`: `role == "designer" && env == "DEV"`.
    - `access.designer_history`: `role == "designer"` (in `DEV`, `UAT` or
      `PROD`).
    - `access.record_write`:
      `env == "DEV" && !app_admin && (designer_edit || editor)`.
    - `access.app_admin_view`: `app_admin`.
    - `access.app_admin_manage`: `app_admin && env == "DEV"`.
  - Does not deserialize `forms.body`; reads only the authenticated
    session/principal, `bindings` (`SELECT core, version FROM bindings WHERE app=?`),
    and (when bound and `designer_edit` is true) `layer_grants` via
    `layers::editable`.
- **Per-layer editing access and `layers[].reason` values**:
  - When the session app is **unbound**: `"layered": false`, `"core": null`, and
    `"layers": []`.
  - When the session app is **bound** to a shared core `(name, version)`:
    `"layered": true`, `"core": {"name": name, "version": version}`, and
    `"layers"` contains four entries in fixed order `["ISV", "LOC", "DEV", "CUS"]`,
    each `{"layer": L, "editable": bool, "reason": REASON}` using these exact
    `reason` codes:
    - `"operator_only"`: always returned for `ISV` (`editable: false`), which is
      managed only through offline operator CLI commands.
    - `"designer_dev"`: returned for `DEV` (`editable: true`) when
      `access.designer_edit` is true (`DEV` designer).
    - `"granted"`: returned for `LOC` or `CUS` (`editable: true`) when
      `access.designer_edit` is true and the designer holds a `layer_grants`
      entry for that layer on the session app.
    - `"no_grant"`: returned for `LOC` or `CUS` (`editable: false`) when
      `access.designer_edit` is true and the designer does not hold a grant for
      that layer.
    - `"read_only_env"`: returned for `LOC`, `DEV` and `CUS` (`editable: false`)
      when `access.designer_history` is true in `UAT` or `PROD` (dormant
      `layer_grants` rows are never queried or disclosed in read-only
      environments).
    - `"not_designer"`: returned for `LOC`, `DEV` and `CUS` (`editable: false`)
      for non-designer sessions (`viewer`, delegated `editor` and `app-admin`;
      dormant `layer_grants` rows are never disclosed).

Exact `200 OK` JSON shape for a bound app:

```json
{
  "user": "alice",
  "app": "inventory",
  "instance": "demo",
  "env": "DEV",
  "role": "designer",
  "editor": false,
  "app_admin": false,
  "access": {
    "designer_edit": true,
    "designer_history": true,
    "record_write": true,
    "app_admin_view": false,
    "app_admin_manage": false
  },
  "layered": true,
  "core": {
    "name": "starter",
    "version": 1
  },
  "layers": [
    { "layer": "ISV", "editable": false, "reason": "operator_only" },
    { "layer": "LOC", "editable": false, "reason": "no_grant" },
    { "layer": "DEV", "editable": true, "reason": "designer_dev" },
    { "layer": "CUS", "editable": true, "reason": "granted" }
  ]
}
```

For an unbound app, `"layered"` is `false`, `"core"` is `null`, and `"layers"`
is `[]`, with all top-level identity, role and `access` fields unchanged.

- **Zero DB writes, zero audit rows and zero sensitive fields**:
  - Strictly read-only: performs zero SQLite writes and inserts **zero** rows
    into `events` on both `200 OK` and any `4xx` refusal (`400`, `401`, `405`,
    `412`, `422`).
  - Never includes sensitive or cross-principal fields: `token`, `key`,
    `digest`, `expires`, `origin`, `cookie`, session tokens, database paths,
    server internals, or `members`/`users`/`grants` for other users or apps are
    never present.
- **0.25 UI hooks**:
  - In `#masthead-session` before `#btn-logout`,
    `button#btn-my-access[type=button][aria-expanded="false"][aria-controls="my-access-panel"]`
    (**My access**) is visible for all signed-in roles across `DEV`, `UAT` and
    `PROD` on every tab.
  - Inside `#view-workspace` above `.data-tabs`,
    `section#my-access-panel.my-access-panel[aria-labelledby="my-access-heading"][hidden]`
    contains `h2#my-access-heading[tabindex="-1"]` (**My access**, eyebrow
    **Current session**), `button#btn-my-access-refresh[type=button]`
    (**Refresh**), `button#btn-my-access-close[type=button]` (**Close**),
    `p#my-access-status[role=status][aria-live=polite]`,
    `p#my-access-error[role=alert]`,
    `div#my-access-changed[role=status][aria-live=polite]` (with
    `#my-access-changed-text` and `button#btn-my-access-reload[type=button]`
    **Reload workspace**, invoking `confirmLoss(load)`),
    `dl#my-access-summary`, `ul#my-access-capabilities`, and
    `div#my-access-layers-wrap`.
  - Opening, refreshing, failing or closing `#my-access-panel` never mutates
    `dirty`, `catalogDirty`, `recordDirty`, `draft`, `draftInheritLabels`,
    `catalogDraft`, `importPreview` or `csvImportPreview`, and never switches
    the active tab. `401` and `412` delegate to `failure(e)` so dirty drafts are
    preserved in `pendingDraft`. Sequence-guarded requests drop late responses
    after reload, close or `signOut()`, and closing via `#btn-my-access`,
    `#btn-my-access-close` or `Escape` (when `#my-sessions-confirm` is hidden)
    returns focus to `#btn-my-access`.

### 0.26 My Sessions

Version 0.26 extends **My access** with self-service session inspection
(`GET /api/my-sessions`) and explicit, confirmed revocation of **other** active
sessions (`POST /api/my-sessions/sign-out-others`) for all signed-in roles across
`DEV`, `UAT` and `PROD`, while keeping web schema **9** unchanged.

- **`GET /api/my-access` unchanged**:
  - `GET /api/my-access` remains strictly read-only and 100% compatible with
    0.25: zero changes to its route, response shape or forbidden-key invariants
    (it still never includes `expires`, `expires_at`, `expires_in_seconds` or
    `other_active_sessions`).
- **`GET /api/my-sessions`**:
  - **Method**: `GET` only (`axum::routing::any(api)`). Any non-`GET` method
    (`POST`, `HEAD`, `PUT`, `DELETE`, etc.) returns
    `405 {"error": "method not allowed"}` with `Allow: GET` (enforced in `guard`
    after Host/Origin checks and before `Content-Type` checks, and also guarded
    in `api`).
  - **Query string and body**: both forbidden. Any query string
    (`uri.query().is_some()`, including a bare `?`, `?user=alice` or
    `?app=other`) returns `422 {"error": "invalid query"}`. Any non-empty
    request body within the 32 KiB `DefaultBodyLimit` returns
    `422 {"error": "unexpected body"}` (with zero DB writes or audit rows),
    while an oversized body exceeding 32 KiB returns
    `413 {"error": "request too large"}` before route validation. Accepts no
    client-supplied `user`, `app`, `digest`, `token` or session identifier.
  - **Authentication and headers**:
    - Requires a valid `__Host-formalys` session cookie:
      missing, expired, unknown or logged-out cookie →
      `401 {"error": "sign in required"}`; malformed (non-64-char) or duplicate
      cookie → `401 {"error": "invalid session"}`.
    - `X-Formalys-Scope` is **required**:
      missing → `400 {"error": "scope required"}`;
      duplicate, non-UTF-8 or malformed `<user>/<app>` →
      `400 {"error": "invalid scope"}`;
      mismatched against `{session.user}/{session.app}` →
      `412 {"error": "session changed"}`.
    - `X-Formalys-Form-Revision` is optional and not required: an invalid header
      returns `400 {"error": "invalid form revision"}` via global header
      validation, while a valid integer is ignored (session-scoped).
  - **Authorization**: open to **all** signed-in roles (`designer`, `viewer`,
    delegated `editor` and `app-admin`) across `DEV`, `UAT` and `PROD` on both
    unbound and bound apps.
  - **Strictly read-only and single `unixepoch()` snapshot**: executes inside
    the `IMMEDIATE` transaction in `db::scoped` before `load(&tx, &app)`, does
    not deserialize `forms.body`, performs **zero** SQLite writes (does not
    prune expired rows), and inserts **zero** rows into `events` on both
    `200 OK` and any `4xx` refusal. Captures `now` (`SELECT unixepoch()`) once
    inside the transaction, verifies `s.expires > now` for the current session,
    and counts other unexpired sessions with:
    ```sql
    SELECT count(*) FROM sessions WHERE user=?1 AND digest<>?2 AND expires>?3
    ```
  - **Response (`200 OK`, `Cache-Control: no-store`)**:
    ```json
    {
      "expires_at": 1766207800,
      "expires_in_seconds": 1795,
      "other_active_sessions": 2
    }
    ```
    where `expires_at` is the current session's Unix expiry timestamp in
    seconds, `expires_in_seconds` is `(expires_at - now).max(0)` (`>= 1` for a
    valid session), and `other_active_sessions` is an integer `>= 0` (expired
    sessions are excluded).
  - **Forbidden keys**: never includes `token`, `key`, `digest`, `cookie`,
    `origin`, `sessions`, `rowid`, session lists, or any other account's data.
- **`POST /api/my-sessions/sign-out-others`**:
  - **Method, Origin and Content-Type**:
    - `POST` only (`axum::routing::any(api)`). Any non-`POST` method (`GET`,
      `HEAD`, `PUT`, `DELETE`, etc.) returns
      `405 {"error": "method not allowed"}` with `Allow: POST` (enforced in
      `guard` after Host/Origin checks and before `Content-Type` checks, and
      also guarded in `api`).
    - Exact `Origin` matching `s.context.origin` is required
      (`403 {"error": "unexpected origin"}`), `Content-Type` must be
      `application/json` (`415 {"error": "expected JSON"}`), and the 32 KiB
      body limit applies.
  - **Query string**: forbidden (`uri.query().is_some()`, including `?` or
    `?user=...`) → `422 {"error": "invalid query"}`.
  - **Authentication, scope and authorization**: identical to
    `GET /api/my-sessions` (`__Host-formalys` cookie → `401`, required
    `X-Formalys-Scope` → `400` / `412`, optional `X-Formalys-Form-Revision`
    ignored when valid and `400` when invalid, open to all signed-in roles
    across `DEV`, `UAT` and `PROD` on unbound and bound apps).
  - **Strict request body**: exact JSON object `{"confirm": true}` parsed with
    a custom map-only visitor that rejects non-object values (such as `[true]`),
    duplicate `"confirm"` keys, and any unknown fields:
    ```json
    { "confirm": true }
    ```
    Missing `confirm`, `confirm: false`, non-boolean `confirm`, invalid JSON,
    empty body, or any extra/unknown field (`user`, `app`, `session`, `digest`,
    `token`, etc.) returns `422 {"error": "confirmation required"}` with
    **zero** DB writes and **zero** `events` audit rows.
  - **Transactional revocation and audit**: inside the `db::scoped` `IMMEDIATE`
    transaction (before full `load(&tx, &app)`, without deserializing
    `forms.body`):
    1. Validates `confirm == true` before mutating anything.
    2. Deletes only **other** unexpired sessions for the current user using the
       single transaction `now` (`SELECT unixepoch()`):
       ```sql
       DELETE FROM sessions WHERE user=?1 AND digest<>?2 AND expires>?3
       ```
       Preserves the current session (`digest == current_digest`) and every
       other account's sessions, excludes already-expired rows from the count,
       and records `revoked` = affected row count (`>= 0`; idempotent with
       `revoked: 0` when no other unexpired sessions exist).
    3. Reads the session app's current form revision via
       `load_revision_and_order(&tx, &app)?.0`.
    4. Writes one audit row to `events`:
       ```sql
       INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,'sessions.revoke_others',?,1,NULL)
       ```
       (`action = "sessions.revoke_others"`, `ok = 1`, `target = null` so no
       session metadata leaks into the app-wide `/api/audit` feed).
    5. Commits the transaction.
  - **Response (`200 OK`, `Cache-Control: no-store`)**:
    ```json
    {
      "ok": true,
      "revoked": 2,
      "expires_at": 1766207800,
      "expires_in_seconds": 1790,
      "other_active_sessions": 0
    }
    ```
  - **Forbidden keys**: never includes `token`, `key`, `digest`, `cookie`,
    `origin`, `sessions`, `rowid`, session lists, or any other account's data.
- **Operational invariants**:
  - **Shared cookie tabs**: browser tabs sharing the same `__Host-formalys`
    cookie share the current session and remain signed in when other sessions
    are revoked.
  - **No key rotation**: revoking other sessions deletes only those other
    `sessions` rows and does **not** rotate or revoke the user's login access
    key (App Admin viewer key rotation in `DEV` and offline `formalys-web issue`
    are separate).
  - **No schema or login changes**: web schema stays **9**; `/api/login`,
    `/api/logout` and cookie attributes (`__Host-formalys`,
    `Secure; HttpOnly; SameSite=Strict; Max-Age=1800`) are unchanged, with no
    new grants, SSO or AI behavior.
  - **No automatic mutation retries**: the studio sends at most one
    `POST /api/my-sessions/sign-out-others` per explicit user confirmation and
    never retries automatically on network or `5xx` errors.
- **0.26 UI DOM contract**:
  - Inside `#my-access-panel` (between `#my-access-layers-wrap` and
    `.my-access-footnote`),
    `section#my-sessions-section.my-sessions-section[aria-labelledby="my-sessions-heading"]`
    contains:
    - `h3#my-sessions-heading.my-sessions-heading[tabindex="-1"]`
      (**Active sessions**),
    - `p#my-sessions-status.my-sessions-status.body-copy[role=status][aria-live=polite][hidden]`,
    - `p#my-sessions-error.inline-error.inline-error-block[role=alert][hidden]`,
    - `p#my-sessions-notice.my-sessions-notice.banner.banner-success[role=status][aria-live=polite][hidden]`,
    - `dl#my-sessions-summary.my-access-summary` (**Current session expires**
      and **Other active sessions**),
    - `div.my-sessions-actions` holding
      `button#btn-my-sessions-revoke.btn.btn-secondary.btn-sm[type=button]`
      (**Sign out other sessions**, disabled when `other_active_sessions === 0`
      or while a request is in flight),
    - `div#my-sessions-confirm.my-sessions-confirm.banner.banner-warning[role=region][aria-label="Confirm sign out of other sessions"][hidden]`
      containing `p#my-sessions-confirm-text.my-sessions-confirm-text` and
      `div.my-sessions-confirm-actions` with
      `button#btn-my-sessions-confirm-yes.btn.btn-danger.btn-sm[type=button]`
      (**Confirm sign out**) and
      `button#btn-my-sessions-confirm-cancel.btn.btn-quiet.btn-sm[type=button]`
      (**Cancel**),
    - `p.my-sessions-note.body-copy` explaining shared cookie tabs and that
      signing out other sessions does not rotate the user's access key.
  - Opening `#my-access-panel` or clicking `#btn-my-access-refresh` triggers
    `loadMyAccess()` and `loadMySessions()` independently. Clicking
    `#btn-my-sessions-revoke` opens `#my-sessions-confirm` without sending a
    `POST` and moves focus to `#btn-my-sessions-confirm-cancel`. Clicking
    `#btn-my-sessions-confirm-cancel` or pressing `Escape` while
    `#my-sessions-confirm` is visible hides `#my-sessions-confirm` without
    sending a `POST`, keeps `#my-access-panel` open, and returns focus to
    `#btn-my-sessions-revoke`. Clicking `#btn-my-sessions-confirm-yes` disables
    session action buttons and `#btn-my-access-refresh` while in flight and
    sends one `POST /api/my-sessions/sign-out-others` with `{"confirm": true}`.
    `mySessionsLoadSeq` and `user/app` scope checks drop stale responses,
    non-stale `401`/`412` responses delegate to `failure(e)` to preserve dirty
    drafts in `pendingDraft`, zero draft state is mutated, and zero inline
    styles are used.

## 0.28 SSO links

Version 0.28 moves web schema **9 → 10** to add the `sso_links` table. It adds
**no** HTTP route, no login or cookie change and no web write path for links.
The only web API change is one boolean in `GET /api/my-access`.

- **Schema 10** (`src/web/migration_010.sql`): table `sso_links(user PRIMARY KEY
  REFERENCES principals(user) ON DELETE CASCADE, issuer, subject, app, role CHECK
  IN ('designer','viewer','editor','app-admin'), at DEFAULT unixepoch(),
  UNIQUE(issuer, subject))`, then `PRAGMA user_version=10`. `app` and `role` are a
  snapshot of the principal's app and effective role at link time. Migration runs
  in the existing single IMMEDIATE transaction. A failure leaves version 9.
- **Preflight on 9 or 10**: `db::open_readonly` accepts `user_version` 9 or 10.
  On 9 the link checks are skipped. Any other version returns
  `unsupported web schema version`.
- **`GET /api/my-access` gains `access.sso_linked`**: a boolean, `true` when
  `sso_links` has a row for the session user, otherwise `false`. The route, query
  rules, headers, status codes and all other keys are unchanged. Nothing else
  from the link is returned: no issuer, subject, fingerprint, app or timestamp.

Exact `200 OK` addition inside `access` (other keys as in
[0.25 my access](#025-my-access)):

```json
"access": {
  "designer_edit": true,
  "designer_history": true,
  "record_write": true,
  "app_admin_view": false,
  "app_admin_manage": false,
  "sso_linked": false
}
```

- **Forbidden keys**: `issuer`, `subject`, `fingerprint`, `sso_links` and any link
  timestamp never appear in any `/api/*` response.
- **UI (0.28 DOM contract)**: one row in `#my-access-panel`, labelled **Corporate
  sign-in**, shows **Linked** or **Not linked** with the hint text **Sign-in still
  uses your Formalys key.** It uses the existing My access summary styles and
  reads only `access.sso_linked`.
- **Audit log view**: `sso.link` and `sso.unlink` events are shown like other
  events. They carry the target user and app, never raw identity values.
- **CLI, not HTTP**: `sso-link-apply`, `sso-link-list` and `sso-link-revoke` are
  operator commands. Their contract is in [SSO account links](sso-links.md).
- **No SSO login**: nothing reads `sso_links` for authentication. `/api/login`,
  `/api/logout` and the `__Host-formalys` cookie attributes are unchanged.

## 0.32 Instance updates

The six routes below require an active session for a designer with a local update-operator grant for the session's user and app. The permission applies in DEV, UAT and PROD. The actor comes from the session, never the body. See [Instance updates](web.md#instance-updates-032) for grants and operating steps.

| Method and route | Request body | Success |
|---|---|---|
| `GET /api/updates` | None. Optional sole query `id=REQUEST_ID` selects a receipt. | `200` status |
| `POST /api/updates/check` | JSON `{}` | `202` job receipt |
| `POST /api/updates/fetch` | JSON `{"version":"X.Y.Z"}` | `202` job receipt |
| `POST /api/updates/upload` | Raw bundle, `application/octet-stream`, with one `Content-Length`; no `Transfer-Encoding`. | `202` job receipt |
| `POST /api/updates/apply` | JSON `{"version":"X.Y.Z","if_current":"X.Y.Z","confirm":true}` | `202` job receipt |
| `POST /api/updates/rollback` | JSON `{"version":"X.Y.Z","if_current":"X.Y.Z","confirm":true}` | `202` job receipt |

Every route requires one `X-Formalys-Scope: user/app` matching the session and the session cookie. Host must match the configured origin. Every POST requires one exact `Origin` and one `X-Formalys-Update-Id: SECONDS-HEX`, where `SECONDS` is decimal Unix seconds and `HEX` is 32 lowercase hexadecimal characters. The supervisor accepts new IDs at most 600 seconds old and 60 seconds in the future. GET also checks Origin if it is supplied. POST routes reject query strings; status rejects other query forms. JSON bodies must be objects with exactly the listed fields; version components are decimal, at most nine digits each, with no leading zeros except `0`. JSON requests use `application/json` and the normal 32 KiB limit. Uploads are limited to 80 MiB, 120 seconds total and 10 seconds idle, with one upload at a time. All replies have `Cache-Control: no-store`.

A status contains `runner`, `current`, `previous`, `highest_healthy`, `latest`, `staged`, `last_switch`, `job` and `now`. A job receipt contains `id`, `op`, `state`, `phase`, `from`, `target`, `txid`, `at`, `error` and `active_version`; unavailable values can be null. States are `queued`, `running`, `succeeded`, `failed` and `restored`. Accepted repeats return `202` with the receipt. Worker failures appear in the receipt; a `202` does not mean the job succeeded. The browser polls status and does not automatically repeat POSTs.

Errors use `{"error":"CODE"}`. The update routes return:

| HTTP | Codes |
|---|---|
| 400 | `bad_request`, `id_expired` |
| 401 | `unauthenticated` |
| 403 | `forbidden` |
| 404 | `not_found` |
| 405 | `bad_request` (wrong method; `Allow` names the permitted method) |
| 408 | `timeout` |
| 409 | `busy`, `id_conflict`, `stale_selection` |
| 412 | `scope_mismatch` |
| 413 | `too_large` |
| 415 | `unsupported_media` |
| 503 | `unavailable`, `unsupported_protocol`, `storage`, or `starting` while the web process is not active |

Job errors include `timeout`, `network`, `verification`, `incompatible`, `downgrade`, `legacy_target`, `stale_selection`, `forbidden`, `no_space`, `storage`, `interrupted`, `snapshot_failed`, `trial_failed` and `recovery_failed`.
