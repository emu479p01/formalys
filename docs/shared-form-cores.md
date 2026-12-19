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

Formalys 0.19 adds cross-instance core packages, a single-use change preview
and impact-checked core rollback. See [portable ISV cores](portable-cores.md).
Record JSON and CSV transfer continue to transfer records.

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

## Field layer history

Version 0.22 lets a Designer see how one field became its current form. In
the Designer tab, choose **Layer history** beside a field's owner badge. The
panel is read only and shows the saved state, not the draft.

- **Who can use it.** Only a designer of the app can open the panel, in `DEV`
  or in the read-only `UAT` and `PROD` simulations. Viewers and app
  administrators do not see the button.
- **Saved state only.** The panel reads the last saved form. Changes you have
  not saved are not included, and a banner says so when the draft is dirty.
  Your draft stays in place while the panel is open.
- **Through the selected layer only.** The history stops at the layer you have
  selected in the layer selector. Layers above it are omitted, so a field added
  by a higher layer appears as unknown when you view a lower layer.
- **Session app only.** The field ID is looked up only in the app of your
  session. Fields of other apps that share the same core are not visible.
- **Unknown or hidden fields.** An ID that does not exist, belongs to another
  app, or is added by a layer above the selected one returns the same `404`.
  The response never reveals that a higher-layer field exists.
- **Unbound and legacy apps.** An app that is not bound to a shared core has no
  layer history. The API returns `409`, and the Designer shows no button.
- **No record values.** The history contains form definitions only. It never
  shows record values, saved views, members or other apps' overlays.

### Reading the steps

The panel lists one step for each layer from the field's owner up to the
selected layer, in order:

- **Defined** is the owner layer, where the field was created. It gives the
  label, kind, required flag and the options at that layer.
- **Changed** means the layer changes the field. It can set a label override,
  and it can add choice options. An option that a lower layer already supplies
  is listed as already present and is not added again.
- **Inherited** means the layer does not change the field. The field keeps the
  result of the layer below it.

Each step also shows the result after that layer, so you can follow the label
and option list from the owner to the selected layer.

### Effective result

The last section shows the field as composed through the selected layer (the
same as the Designer view through that layer). Through `CUS` this is the field
that Records, reports and transfer use. It gives the final label, with the layer that set
it, and the final options. Each option is marked with its origin layer, which
is the first step whose result contains that option.

The panel also shows the stable field ID, the owner layer and the kind and
required flag from the owner. Field IDs and option text come from the form
definitions. The panel is for reading only, so use the normal Designer controls
to make changes.

### Keyboard and layout

Tab reaches **Layer history**. Enter or Space opens the panel, and focus moves
to its heading. Escape or **Close** closes the panel and returns focus to the
button. The panel is readable at 360 pixels wide. Long field IDs wrap.

The API is described in [web-contract.md](web-contract.md#022-field-layer-history)
and the web guide in [web.md](web.md#field-layer-history-designer-tab).
