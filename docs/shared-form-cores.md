# Shared form cores and app layers

In Formalys 0.18, one instance can store versioned ISV form definitions
that multiple apps use. Each app binds explicitly to a core version and
keeps its own overlays. Binding an app shares the form definition.
Records, saved views, members, permissions, and revision history remain
scoped to that app.

| Layer | Scope |
| --- | --- |
| ISV | Versioned core shared within the instance |
| LOC | Localization and other site-specific app changes |
| DEV | App designer changes |
| CUS | Customer-specific app changes |

Designer shows the layer that owns each field. Choose a layer to view that
stage of the form. The layers above it are applied when users open Records.
An editable layer can add optional fields, append choice options, and
override display labels. Inherited field IDs and types are protected.
Layer writes depend on the signed-in user's permissions and the instance
environment. UAT and PROD are read-only.

Records, reports, saved views, and record transfer use the effective form.
A core change can add fields without rewriting old records. An existing
record displays a blank value for an optional field it predates. App
history records the effective form revisions. For a bound form, history
is available for inspection and the legacy single-form restore action
is disabled.

## Upgrade an existing instance

Back up the stopped database before opening it with 0.18. Formalys upgrades
schema 7 to schema 8 in one transaction. Existing forms stay independent
until explicitly bound. Recover a pre-upgrade backup with the matching
0.17 kit. See the [Home upgrade instructions](../deploy/home/README.md#manual-upgrade-from-017-to-018-with-the-same-state)
for the backup and rollback sequence.

Core package transport between instances is planned for 0.19, with a
two-step change preview and apply. It is not in 0.18. Core-version rollback is
not supported in 0.19; recovery uses a backup. See
[portable ISV cores (planned for 0.19)](portable-cores.md). Record JSON and CSV
transfer continue to transfer records.

## Publish, bind, and upgrade a core

The operator runs `formalys-web` locally with access to the private web
database. Use the database's instance, environment, and origin when
running these commands. The first 0.18 command that opens a schema 7
database upgrades it, including a preview or list command. Back up the
stopped database before that first command. For example, in the Native
Home kit:

```bash
db="$FORMALYS_HOME/formalys.db"
origin=https://formalys.test:18443
studio() { ./formalys-web "$1" "$db" home DEV "$origin" "${@:2}"; }
```

The first version of a core is a JSON file of at most 32 KiB. Use stable
field keys. Formalys derives the shared ISV field ID from the core name
and field key, so `state` in the `asset` core has ID `isv.asset.state`.

```json
{
  "core": "asset",
  "version": 1,
  "title": "Asset",
  "fields": [
    {
      "key": "state",
      "label": "State",
      "kind": "choice",
      "required": false,
      "options": ["New", "Used"]
    }
  ]
}
```

```bash
studio core-publish asset-v1.json
studio core-list
studio core-preview inventory asset 1
```

Review the preview's target app, current revision, added fields, label
changes, choice additions and record count. Apply it using the
`from_version` and `app_revision` from that specific preview. For an
unbound app at form revision 3, the example is:

```bash
studio core-apply inventory asset 1 0 3
```

Preview and apply separately for each app. Each app stays on its chosen
version until apply succeeds for that app. If the selected app is edited
after a preview, run the preview again and review the updated changes.
The apply checks compatibility again and publishes the binding and the
effective form together. Core revisions can append choice options and add
optional fields. Keep prior field keys and kinds when publishing a higher
version. If the core adopts a choice already supplied by an overlay, the
effective form keeps one copy in its established position. Existing app
fields retain their IDs and become DEV-owned, including fields with older
`isv.f…` IDs. A different
existing app title becomes a DEV title override. If an app has records,
the core fields it adds must be optional. Binding rejects a label collision,
such as both the app and the core defining an `Item` field. Rename the app
field and preview again. A layer can remove a field it owns only when
the app's records and higher-layer customizations permit removal.

A DEV designer can edit the DEV layer of their own bound app. The operator
can grant or revoke LOC and CUS access for an individual designer in
that app:

```bash
studio layer-grant alice inventory LOC
studio layer-revoke alice inventory LOC
```

Core publication, apply, and layer grants are available in DEV. The audit
attributes these offline actions to `@operator`.
