# Portable ISV cores

Formalys 0.19 moves a published ISV core between installations. The receiving
instance stores the core versions independently of its apps. Choose the core
version for each app explicitly. The app keeps its own LOC, DEV and CUS layers,
records, saved views, access and form history.

## Transfer a core

Run these commands from the installation with local operator access to its
private database. Use the configured database path, instance, environment and
origin for each installation. The following wrapper is for a Native Home kit.

```bash
studio() {
  ./formalys-web "$1" "$FORMALYS_HOME/formalys.db" home DEV \
    https://formalys.test:18443 "${@:2}"
}
```

1. On the source, run `studio core-export asset 2 > asset-v2.json`.
2. Transfer the file using your trusted distribution channel.
3. On the receiving installation, run `studio core-import asset-v2.json`,
   then `studio core-list` to inspect installed versions.

All four portable core commands require DEV. A `formalys.core.v2` JSON package
holds the core's lineage identity, name and published ISV definitions through
the requested version. The limit is 128 definitions and 4 MiB. Each definition
may be at most 32 KiB in its canonical form. A version that an earlier
release stored over that size is refused on export with a 413 that names it. Version numbers
may have gaps. Packages contain form titles and field definitions. Review that
content before sharing with another site. Records, views, overlays, app
bindings, keys, grants and audit history stay in their own database.

An import succeeds when either the installed or incoming history is an exact
prefix of the other, under the same lineage identity. Re-importing already
installed definitions succeeds with an empty `added` list. A reused name
with a different lineage, a lineage claimed by another name, a changed
definition at an existing version, or divergent histories is rejected.
A cloned schema 8 database with no lineage yet should get its first export
from the authoritative installation. Independently published or migrated
same-name cores cannot be combined by importing over them. The operator
chooses the source to trust. Package identity and history validation verify
consistency with installed versions.

Field IDs stay stable across installs. For example, field key `state` in
core `asset` has ID `isv.asset.state`.

## Bind, upgrade or roll back one app

Run `studio core-change-preview inventory asset 2`. Review the target app
and version, app revision, record count, title, added or removed fields and
options, changed labels and required flags. Apply with
`studio core-change-apply TOKEN`, substituting the token from the reviewed
preview. Keep the token private. It expires in 10 minutes, a new successful
preview replaces it for that app, and an apply attempt consumes it even if
the app's state now blocks the change. After a refusal, review a fresh preview.

For rollback, request the earlier installed version in the same preview
command. Formalys checks the effective form with the app's overlays and
blocks the move if an overlay depends on an unavailable field, a stored
record uses a removed field or choice, a saved view depends on a removed
field or choice, or the target requires values that existing records lack.
Resolve the reported dependency and preview again. A successful change
publishes a new form revision and audits the action. Earlier history and
stored data remain available. Other apps keep their bindings.

## Impact summary across apps

Run `studio core-change-impact asset 2` to see, in one read-only report, how
moving every app bound to core `asset` to version 2 would turn out. It is an
operator command for one DEV instance, the same way as the preview. It does
not replace `core-change-preview`, which still issues the token for one app.

```bash
studio core-change-impact asset 2
```

The command prints one JSON object on stdout. On a refusal it prints only the
message on stderr and exits 1; the status codes below name the kind of refusal.
Read it as JSON: the object is printed on one line with its keys in
alphabetical order, so compare parsed values, not text. The top level has these keys:

- `ok` is `true`, `core` is the core name and `version` is the target version.
- `read_only` is always `true`.
- `apps_total` is the number of apps listed in `apps`.
- `counts` holds `safe`, `blocked` and `unchanged`, the number of apps with
  each outcome.
- `blocker_categories` lists only the categories that have at least one app,
  in this fixed order: `data`, `views`, `layers`, `unsupported`. Each entry is
  `{"category","apps","blockers","action"}`, where `apps` is the number of apps
  with a blocker in that category and `blockers` is the number of blockers.
- `apps` lists one entry for each app, ordered by app name.
- `next_step` is the fixed text: `Read only. Move one app at a time with core-change-preview APP CORE VERSION, then core-change-apply TOKEN.`

Each app entry has the keys `app`, `from_version`, `app_revision`, `direction`,
`outcome`, `blockers` and `categories`.
`direction` and `outcome` have the same values as the Designer assessment:
`upgrade`, `rollback` or `unchanged`, and `safe`, `blocked` or `unchanged`.
`blockers` holds the same finding objects that the Designer and
`core-change-preview` use, with counts only: `code`, `message`, and where set,
`field`, `label`, `option`, `layer`, `records` and `views`. `categories` lists the
category names of that app's blockers once each, in the same fixed order as
`blocker_categories`.

Blocker categories and their fixed actions:

| Category | Codes | Action |
|---|---|---|
| `data` | `removed_field_has_values`, `removed_option_stored`, `required_missing` | Clear, migrate or fill the named field values in the app's records, or keep the current version. |
| `views` | `removed_field_in_view`, `removed_option_in_view` | Update or delete the saved views that use the named field or option. |
| `layers` | `layer_conflict` | Adjust the named LOC, DEV or CUS layer of the app so it composes with this core version. |
| `unsupported` | `type_changed` | Not supported by a core change; keep the current version or publish a compatible core. |

A blocked app can appear in more than one category, and its `blockers` keep
the order of the Designer assessment. The first blocker is the message that
`core-change-preview` refuses with.

A complete example for core `asset` version 2 is in
[`examples/core-change-impact.json`](../examples/core-change-impact.json). It is
synthetic: three apps, one safe, one blocked by a data and a views blocker, and
one already at version 2.

### Scope and limits

- **DEV only.** The command runs only on a DEV instance. UAT and PROD refuse
  (`403`) with `layer changes are allowed in DEV only`.
- **Unknown version.** If the core or version is not installed, the command
  refuses (`404`) with `unknown core version` before it reads any app.
- **Bounded.** An app is listed when a binding to this core exists. At most
  1000 apps can be listed. If more are bound, the command refuses (`413`) with
  `too many apps bound to this core, at most 1000` before it assesses any app.
- **Unrelated apps are never listed.** Apps bound to another core and apps with
  no binding are not read, listed or counted.
- **Read only.** The command runs in one deferred read transaction that is never
  committed with changes. It writes no audit events, change previews, bindings,
  forms, records or saved views, and it issues no token. On a current (schema 9)
  database every table is the same before and after the command. Like every
  operator command, it first upgrades an older database schema when it opens it.
- **No bulk apply.** The summary never applies a change, and it has no token.
  Move one app at a time: run `studio core-change-preview APP asset 2`, review
  it, then run `studio core-change-apply TOKEN`.
- **No new web endpoint.** The summary is available only through the operator
  CLI. It adds no web route, no web permission and no Designer control. The web
  contract is unchanged.

### Snapshot and stale results

The summary is a snapshot of the state at the time it runs. Each app entry
carries the `from_version` and `app_revision` that were assessed. The
`core-change-preview` and `core-change-apply` commands check these again, so a
stale entry cannot apply a change to a changed app. After you save a form,
change records or saved views, or move an app, run the summary again. For
example, an app blocked by a removed field with values can become `safe` after
those values are cleared, and an app that was `safe` becomes `unchanged` after
it is moved. Its `app_revision` then differs from the earlier entry.

### Redaction

The output holds counts only. It contains no record values, no saved-view names,
queries or owners, no member names, no tokens and no change preview data. Field
IDs, labels and option strings come from form definitions, as in the Designer
assessment.

## Designer impact assessment

A signed-in DEV Designer can check a core change before the operator runs a
preview. Open **Installed versions** on the DEV layer. The list shows every
installed version of the app's current core except the current one. Newer
versions are upgrades and older versions are rollbacks. Choose any installed
version, so a rollback can be assessed too. The current version is disabled
and marked "(current)".

The assessment is read only. It applies nothing and writes no audit events,
previews, bindings, forms, records or saved views. The Designer has no apply
button. The local operator still issues and applies the token with
`core-change-preview` and `core-change-apply`. For an unbound app, use the
operator preview to review its first binding.

The assessment uses the same check as `core-change-preview`. The outcome is
one of these:

- **Safe.** The operator can apply the version to this app. The impact
  sections show the same added or removed fields, options, labels, required
  flags and record count as the operator preview. For example, the banner
  reads "Safe: the operator can apply version 2 to this app."
- **Blocked.** One or more issues must be resolved before the operator can
  apply the version. The banner reads "Blocked: 1 issue(s) must be resolved
  before the operator can apply version 3." The panel lists every blocker, not
  only the first one. The operator preview refuses with the first listed
  message.
- **Unchanged.** The version is the current one. No banner appears.

Each blocker has a plain-language explanation and a step to take. The panel
shows counts, field IDs, labels and option names from the form definitions.
It never shows record values or saved-view names.

- **Layer conflict** (`layer_conflict`). The version does not fit with a local
  layer (LOC, DEV or CUS) of this app. The panel names the layer and the field
  or label that collides. Adjust that layer, for example by renaming a label or
  removing a field that the core now defines, then assess again.
- **Removed field with values** (`removed_field_has_values`). The version
  removes a field that N records store values in. Clear or migrate those values,
  or keep the current version.
- **Removed field in a saved view** (`removed_field_in_view`). A saved view of
  this app sorts or filters by a field the version removes. Update or delete the
  N saved views that use it, or keep the current version.
- **Type changed** (`type_changed`). The version changes the type of a field.
  A core change cannot do that. Keep the current version, or ask the core owner
  to publish the new type under a new field key.
- **Removed option with values** (`removed_option_stored`). N records store a
  choice option that the version removes. Change or clear those values, or keep
  the current version.
- **Removed option in a saved view** (`removed_option_in_view`). N saved views
  filter on a choice option that the version removes. Update or delete those
  views, or keep the current version.
- **Required field without values** (`required_missing`). The version makes a
  field required, and N records have no value for it. Fill the field in those
  records, or keep the current version.

The local layers block always lists LOC, DEV and CUS.

- **Kept.** A core change always keeps local overlays. Their fields stay as
  they are.
- **Fields and patches.** The number of fields the layer adds, and the number of
  lower-layer fields it changes. For an app that was bound from an existing
  form, the DEV count includes the app's original fields.
- **Touched.** The field IDs, such as `isv.asset.state`, that the change removes,
  relabels, changes options or the required flag of, or that a blocker names.
- **Conflict.** Set when a layer conflict blocker names this layer.

The assessment covers the published form, not an unsaved draft. Save first to
include draft changes.

An assessment shows the form and core version at the time it was requested.
After you save the form, another designer publishes, or the bound version
changes, the panel marks the assessment out of date. The outcome stays hidden
until you refresh it.

## Installation upgrade and recovery

The first open with 0.19 upgrades schema 8 to schema 9 in one transaction.
Before opening the database with 0.19, take a stopped backup and retain the
0.18 kit. Verify existing bound apps after upgrading and take a fresh
stopped backup. See the [Native upgrade guide](../deploy/home/README.md#manual-upgrade-from-018-to-019-with-the-same-state)
or the [Compose guide](../deploy/compose/README.md).

Use the kit that matches the backup schema to verify or recover it. The
0.19 launcher clears outstanding core change previews from a recovered copy
along with sessions and record import previews. Recovery writes a separate
database for inspection. Activating a pre-upgrade backup returns the entire
instance to its state at the backup time. Use the core change workflow above
to roll back a single binding while keeping subsequent changes elsewhere.
