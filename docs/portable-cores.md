# Portable ISV cores (planned for 0.19)

> **Status: planned, not implemented.** Formalys 0.18.0 has no core export or
> import, no change preview token, and no `core-change-*` commands. This page
> is the 0.19 contract that the implementation must meet. Exact file formats,
> token storage and expiry times are not fixed here and will be documented when
> the code lands.

0.18 keeps every published ISV core inside one database. It binds apps to a
core version with `core-preview` and `core-apply`, and it cannot carry a core
to another instance. 0.19 adds a way to move the immutable core lineage between
instances and a two-step change flow with an explicit diff. The rules for
records, layers and history stay as described in
[shared form cores and app layers](shared-form-cores.md).

## What moves between instances

Only the immutable ISV core lineage moves: the core name, its published
versions and the field definitions in each version (keys, labels, kinds,
required flags, choice options and titles).

Never in a core package:

- tenant data: records, saved views, app form history, import previews;
- principals, sessions, access keys and key digests;
- overlays (LOC, DEV, CUS), app bindings and layer grants;
- audit events of the target instance.

## Operator commands

These run offline, with the trusted operator's access to the database, the same
way as the 0.18 `core-publish`, `core-preview` and `core-apply` commands. They
are not reachable from the web. Writes are allowed in `DEV` only, as in 0.18.

| Command | Planned behaviour |
| --- | --- |
| `core-export CORE VERSION` | Writes one JSON document for the core lineage to stdout. Read-only. Fails when that version is not published. |
| `core-import FILE` | Validates a core package and publishes its versions into this instance. It binds no app and changes no existing row. |
| `core-change-preview APP CORE VERSION` | Prints the explicit diff that applying `CORE VERSION` to `APP` would make, and one single-use token. Writes nothing to the app. |
| `core-change-apply TOKEN` | Applies exactly the previewed change, once, if the token is still valid. |

### Export

- The output is deterministic: exporting the same lineage twice gives the same
  bytes, so an operator can compare two packages directly.
- The package carries the core definitions only. It carries no tenant data,
  keys, overlays or grants, as listed above.
- Treat the output as internal. It is not a secret store, but it names your
  core fields and options.

### Import: lineage and version collisions

Import is strict and all-or-nothing. It is checked against the target's
existing versions of the same core name:

1. **New lineage.** When the target has no versions of that name, the imported
   versions become its first versions.
2. **Extension.** A version above the target's latest must extend it under the
   same rules as `core-publish`: keep every field key and kind, only append
   choice options, and add optional fields only.
3. **Exact retry.** When the same name and version already exist with an
   identical definition, the import succeeds, writes no new version and records
   no second import. Running the same command again is safe.
4. **Same version, different definition.** Refused with `409`. Nothing changes.
5. **Not above the latest.** A version at or below the target's latest that is
   not an exact retry is refused, as `core-publish` already refuses it.
6. **Incompatible lineage.** A package whose fields conflict with the target's
   history is refused, and the refusal names the first conflicting field key.

A refused import leaves the database as it was.

### Stable IDs

Field IDs are derived from the core name and the field key
(`isv.<core>.<key>`, see [stable field IDs](stable-field-ids.md)). Importing the
same lineage into another instance therefore gives the same IDs. A field key
cannot be renamed in a published core, because that would change its ID.

### Inspecting imported definitions

An imported version is inspected read-only in the Designer of an app bound to
that lineage. The review changes no layer. Binding itself still happens only
through `core-change-apply`.

## Previewing and applying a core change to one app

`core-change-preview APP CORE VERSION` runs the same checks as the 0.18
`core-preview`:

- the app is not bound to a different core;
- `VERSION` is newer than the app's current bound version, or the app is
  unbound;
- layer clashes are refused, such as an app and a core both defining an
  `Item` field;
- when the app has records, every added field is optional.

The preview then prints the explicit diff: added fields, label changes, added
choice options, the title, the record count, the current bound version and the
app's form revision. It returns a single-use token.

The token:

- is bound to that exact preview: the app, the core lineage, the target
  version, the current bound version, the app revision and the diff;
- expires after a fixed time and is then refused;
- works once. A second use is refused;
- grants nothing beyond the diff it was issued for.

`core-change-apply TOKEN` takes only the token. It checks the token, then checks
the app's binding and revision again. If the app changed after the preview, it
refuses and asks for a new preview. Apply is one transaction: the binding and
the effective form change together, with the same audit actions as 0.18
(`core.bind` for an unbound app, `core.upgrade` otherwise).

## Records, views, overlays and history

- Records, saved views, members, permissions and app history stay with each app.
  Import and apply never rewrite them.
- Records keep their stable field IDs. A core change that adds an optional field
  shows a blank value in older records, as in 0.18.
- Overlays (LOC, DEV, CUS) stay in place. The apply rules for them do not change.
- Apply writes a form revision and an audit event, as a 0.18 bind or upgrade
  does. Earlier revisions remain available to inspect.

## Rollback

### Logical core rollback is not supported

"Logical" rollback means moving an app back to an earlier core version without
restoring the database. 0.19 does not provide it:

- A published core version is immutable. The database triggers that refuse
  updates and deletes on `cores` stay in place.
- Versions only increase. An app can move only to a version above its current
  one. 0.18 already refuses an apply that does not raise the bound version.
- To undo a bad core change, publish a new higher version that fixes it, or
  restore a backup (below).

Blockers that stop an attempted move to an older version. The checks below are
enforced by 0.18 `core-apply` today and are expected to stay in 0.19:

- the app is bound to a newer version than the one requested, or to a
  different core;
- the app has records and the new form does not keep every existing field with
  its kind and options, or adds a required field (`fields::compatible`);
- an overlay patch refers to a field the target version lacks (`a layer
  overrides a missing field`);
- the combined layers clash: two fields with the same ID or label, or options
  added to a field that is not a choice.

### Physical rollback and recovery

A physical rollback restores the whole database from a backup. Everything
written after that backup is lost, including imported core versions, bindings
and records. The steps, with matching binaries:

1. Stop the running server and confirm it is stopped.
2. Keep the current stopped database as a separate copy before restoring, so
   nothing is lost by accident.
3. Restore the pre-upgrade backup into the state directory, with the same file
   mode as before.
4. Start the server with the binary that matches the backup's schema. A schema 8
   backup needs the 0.18 binary.

A 0.18 binary refuses a schema 9 database with `unsupported web schema version`
(this is covered by a test in `src/web/db.rs`). So never start 0.18 on a
database that 0.19 has upgraded, unless you have first restored a schema 8
backup.

The Home launcher's `verify-backup` and `recover` accept only backups whose
schema matches the sibling `formalys-web`. To check a schema 8 backup, use the
0.18 kit. To check a schema 9 backup, use the 0.19 kit.

## Schema 9

0.19 moves web schema 8 to schema 9. The change is additive: it adds tables or
columns for portable core transport and rewrites no existing table. Existing
records, forms, history, views and roles keep their values. The upgrade runs
in one transaction on the first open with 0.19, as the 0.17 and 0.18 upgrades
did. Its exact table list is not fixed here.

Planned upgrade order, the same shape as the 0.18 upgrade in
[deploy/home/README.md](../deploy/home/README.md#manual-upgrade-from-017-to-018-with-the-same-state):

1. Stop the server and confirm with `status`.
2. Take a stopped backup and keep it with the 0.18 kit.
3. Start 0.19 on the same state. Check an existing form, record and saved view
   before using the new commands.
4. Take a new stopped backup for the 0.19 kit.

No kit has been built or tested for schema 9 yet. The launcher and Compose
instructions for 0.19 will be written and checked when the kits are built.

## Open questions

These are not decided. They must be settled before 0.19 is released:

- Is `core-export` allowed in UAT and PROD, or only in DEV?
- Does `core-export CORE VERSION` export that version only, or the whole
  lineage up to it?
- Are version gaps allowed on import? `core-publish` allows them today.
- How does an app that is not yet bound inspect an imported definition?
- What are the file size limit for `core-import` and the token expiry time?
