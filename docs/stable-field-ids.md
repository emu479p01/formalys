# Stable field IDs in 0.17 (schema 7)

The web sandbox remains local and synthetic. Use synthetic fixtures, fake
identities and synthetic records only.

## Field identity

- Every field of an app's saved form has a durable `id`. The server generates it.
  Fields that exist when the schema 7 upgrade runs receive IDs in that upgrade.
  Fields added later receive IDs when they are saved. IDs use the `isv.*`
  namespace.
- An ID is never reused, never derived from the label or the position, and never
  chosen by the client.
- Clients echo the ID the server returned for each existing field when they save
  the form. Send `X-Formalys-Field-Ids: 1` when using field identities, including
  when replacing every field. Omitted IDs then always describe new fields.
  An unknown ID, a foreign app's ID, or the same ID used twice returns `422`.
- Renaming a field with its ID keeps that identity. Older clients may omit all IDs for compatible edits in place. Moving an existing label to a different position while records exist requires IDs.

## Storage binds to IDs

- Persisted record values are bound to field IDs. A row written before an
  optional field was added can omit that key and reads back as `null`.
- Saved-view field references (sort, value filter) are stored by field ID.
- A reorder therefore moves no stored value. It changes only the order in which
  the current form presents the fields.
- The schema 7 upgrade binds the existing positional values of each row to the
  IDs of the fields they belong to in the current form, in one transaction.

## API representations stay positional

The API keeps its positional shapes. Clients keep reading and writing them as
before:

- `values` in `GET /api/records`, `GET /api/report`, `GET /api/export`,
  `POST /api/import`, and the CSV import and export use the **current** field
  order. The server projects the ID-bound storage into that order on read.
- The `field` index in filters, the `sort` index are zero-based positions in the current form, as in 0.16. CSV columns follow the current form order.
- Because the order is the current order, a reorder changes what a positional
  client sees. Clients read the current form before they write values.
- The studio sends `X-Formalys-Form-Revision` with positional data requests.
  The server returns `409` if another session changed the form. API clients
  can send the same optional header or include `revision` in a view-create body.
- The export package and the JSON and CSV import keep their exact-schema
  checks. They compare against the current form, in current order.

## Designer rules while records exist

From 0.17 the ID-aware Designer can, while records exist:

- **reorder** existing fields. A reorder changes no stored value, record ID,
  record version or saved view. It saves a new form revision as any save does;
- **insert optional fields** at any position. A new field is optional, and
  existing rows read back with `null` in it.

The remaining Designer rules still apply:

- removing a field, changing a kind, making a field required, and removing,
  renaming, reordering or inserting choice options are refused with `409`;
- required may still change only from true to false;
- choice options may still only have new options appended, in the same order;
- the total stays 1 to 32 fields;
- with no records, any valid form is accepted.

## Form history and restore

- Each saved form and each restore is an immutable revision. The upgrade
  adds IDs to older snapshots and retains their field definitions and revision metadata.
- The migration carries IDs through compatible positional edits and known
  restores. This preserves the legacy behavior of views following a field
  renamed in place. After changes that schema 6 permitted only on empty
  forms, unchanged field labels and kinds retain their IDs. Ambiguous legacy
  shuffles start new field lineages. A saved view becomes invalid if the
  current form lacks a field identity that it uses.
- Restore publishes a new revision with the snapshot's IDs and applies the
  same compatibility rules against the current form.

## Upgrade to schema 7

- A 0.17 `formalys-web` opens an existing schema 6 database in place on first
  start. After verifying the origin, instance and `ENV` as before, the upgrade
  runs in one transaction. It adds the ID bindings, binds the record values and
  saved-view references while preserving record values, IDs and versions,
  form revisions, catalog settings, keys, grants and field definitions. Earlier schema versions go
  through the existing upgrade steps first.
- The upgrade is not deployed automatically. It runs only when an operator
  starts 0.17 on a stopped database.
- Before the first open, stop every older server and keep a private offline
  backup. With the launcher kit, `./formalys-home backup` takes it. The backup is
  the rollback point. It is kept until the upgraded instance has been checked.
- Never run 0.16 on a schema 7 database. 0.16 refuses other schema versions.
- Rollback: stop the server, restore the pre-upgrade backup with mode `0600`,
  put the 0.16 binary back and start it. Anything saved after the backup is
  lost.
- `verify-backup` and `recover` in the 0.17 kit accept schema 7 only. A schema 6
  backup is recovered with the 0.16 kit first. Then start 0.17 on the recovered
  database so that it upgrades.

See [the Home guide](../deploy/home/README.md) for the launcher steps.

Formalys 0.18 uses these field IDs in [shared form cores and app layers](shared-form-cores.md). Formalys 0.19 supports cross-instance core packages. See [portable ISV cores](portable-cores.md).
