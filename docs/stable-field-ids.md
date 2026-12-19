# Stable field IDs in 0.17 (schema 7, planned)

Status: approved design for 0.17. It is not released yet. Until 0.17 ships, the
running contract is 0.16 on schema 6 as described in [records.md](records.md)
and [web-contract.md](web-contract.md). Where this page and those pages differ
after 0.17 ships, this page wins for field identity, reordering and insertion,
and the schema 7 upgrade.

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
  the form. A field without an ID is new. An unknown ID, a foreign app's ID, or
  the same ID used twice in one form returns `422`.
- Labels, positions and choice values are not identities. A rename keeps the ID.

## Storage binds to IDs

- Persisted record values are bound to field IDs, not to field positions. Each
  stored row keeps one value per field ID that exists in the form.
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
- The `field` index in filters, the `sort` index and the CSV header order are
  zero-based positions in the current form, as in 0.16.
- Because the order is the current order, a reorder changes what a positional
  client sees. Clients read the current form before they write values.
- The export package and the JSON and CSV import keep their exact-schema
  checks. They compare against the current form, in current order.

## Designer rules while records exist

From 0.17 the ID-aware Designer can, while records exist:

- **reorder** existing fields. A reorder changes no stored value, record ID,
  record version or saved view. It saves a new form revision as any save does;
- **insert optional fields** at any position. A new field is optional, and
  existing rows read back with `null` in it. Every stored row gets `null` for
  that field in the same transaction, as in 0.16.

The other 0.16 rules still apply, unchanged:

- removing a field, changing a kind, making a field required, and removing,
  renaming, reordering or inserting choice options are refused with `409`;
- required may still change only from true to false;
- choice options may still only have new options appended, in the same order;
- the total stays 1 to 32 fields;
- with no records, any valid form is accepted.

## Form history and restore

- Each saved form and each restore is still an immutable revision. Revisions
  saved from 0.17 on record the field IDs they contain.
- Revisions saved before 0.17 are kept as stored. The contract does not promise
  a field-ID mapping through that history, and no identities are invented for
  it. Restoring such a revision is checked against the current form with the
  compatible-change rules above.
- Restore still appends a new revision and leaves the catalog untouched.

## Upgrade to schema 7

- A 0.17 `formalys-web` opens an existing schema 6 database in place on first
  start. After verifying the origin, instance and `ENV` as before, the upgrade
  runs in one transaction. It adds the ID bindings, binds the record values and
  saved-view references, and changes no record, record version, form revision,
  catalog setting, key, grant or field definition. Earlier schema versions go
  through the existing upgrade steps first.
- The upgrade is not deployed automatically. It runs only when an operator
  starts 0.17 on a stopped database.
- Before the first open, stop every older server and keep a private offline
  backup. On the Home Server, `./formalys-home backup` takes it. The backup is
  the rollback point. It is kept until the upgraded instance has been checked.
- Never run 0.16 on a schema 7 database. 0.16 refuses other schema versions.
- Rollback: stop the server, restore the pre-upgrade backup with mode `0600`,
  put the 0.16 binary back and start it. Anything saved after the backup is
  lost.
- `verify-backup` and `recover` in the 0.17 kit accept schema 7 only. A schema 6
  backup is recovered with the 0.16 kit first. Then start 0.17 on the recovered
  database so that it upgrades.

See [the Home guide](../deploy/home/README.md) for the launcher steps.

## Deferred

- **0.18 layers** (ISV, LOC, DEV and CUS layers) are not part of 0.17. This page
  says nothing about them.
- **0.19 reusable core packages** are not part of 0.17 either.
