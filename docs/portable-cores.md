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

A signed-in DEV Designer can compare installed versions of the app's current
core in **Installed versions** on the DEV layer. The local operator issues
and applies the token. For an unbound app use the operator preview to review
its first binding.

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
