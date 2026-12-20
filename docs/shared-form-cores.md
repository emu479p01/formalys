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

The panel also shows the stable field ID, the owner layer, the kind and
required flag from the owner, and—when the field is owned by a layer below the
selected layer—the inherited label with the lower layer that supplies it
(`<label> (from <layer>)`). Field IDs and option text come from the form
definitions. Opening the panel writes nothing to the server.

### Keyboard and layout

Tab reaches **Layer history**. Enter or Space opens the panel, and focus moves
to its heading. Escape or **Close** closes the panel and returns focus to the
button. The panel is readable at 360 pixels wide. Long field IDs wrap.

## Restore an inherited field label

Version 0.23 lets an authorized `DEV` layer editor clear a saved label override
on a lower-layer field so the layer inherits the label from below again. Web
schema stays 9 with no database migration, and no new role, permission or grant
is added.

- **Who sees the action.** Any designer viewing **Layer history** sees the
  inherited label and source layer when the field comes from a lower layer.
  The **Use inherited label** button appears only in `DEV` when you can edit
  the selected layer (`designer` role with that layer in `layers.editable`),
  the panel is viewing that selected layer, the field is owned by a lower
  layer, and the selected layer's step has a saved `label_override`. Designers
  in `UAT` or `PROD` and designers viewing a read-only layer do not see the
  button.
- **Draft only until you save.** Choosing **Use inherited label** updates the
  in-memory Designer draft without sending a request. It sets the field's draft
  label to the inherited label, marks the field card with **Inheriting label on
  save**, disables the button as **Inheriting label on save** ("Will revert to
  inherited label on save."), and marks the draft dirty—even when the saved
  override text already matched the inherited label. Dirty-draft warnings
  protect the pending revert before switching layers, reloading or leaving the
  page.
- **Cancel in the draft.** Typing in that field's label input cancels the
  pending label inheritance so your edit behaves as an ordinary label change.
- **Save, conflicts, and audit.** Choose **Save revision** to send
  `POST /api/form?layer=L` with `inherit_labels` naming the reverted field IDs.
  The save runs the existing layer permission check (`403` when read-only),
  revision check (`409` on a stale revision, where **Keep draft for review**
  preserves pending `inherit_labels` across rebase), layer composition check
  (`409` if the inherited label collides with another field at `L` or a higher
  layer, rolling back), and `layer.save` audit logging (success and domain
  refusals, without field values).
- **Preservation and propagation.** Reverting clears only the saving layer's
  `label` patch (removing the field's patch entry when no appended choice
  options remain). It preserves appended choice options on that field, other
  fields' patches, higher layers such as `CUS`, stable field IDs, field and
  option ordering, existing records, and unrelated edits in the same save. Once
  the override is cleared, subsequent lower-layer label renames (such as `LOC`)
  and `ISV` core upgrades propagate through that layer automatically.

## Saved label overrides inventory

Version 0.24 gives a Designer a read-only inventory of all saved local field
label overrides on the selected layer of a bound app. In the Designer tab, the
**Saved label overrides** panel loads the selected layer in one scoped request
(`GET /api/layer-label-overrides?layer=L`) instead of querying **Layer history**
per field. Web schema stays 9 with no database migration, and no new role,
permission or grant is added.

- **Who can use it.** Only a designer of the session app can read the inventory,
  in `DEV` or in the read-only `UAT` and `PROD` simulations (including layers
  the designer cannot edit). Viewers (with or without editor access) and app
  administrators receive `403`. Unbound apps return `409` from the API and hide
  the panel in the Designer. Neither reads nor refusals write database changes
  or audit events.
- **Included and excluded fields.** Fields appear in the published Designer
  order through the selected layer:
  - **Includes explicit local label overrides**, including **redundant explicit
    overrides** where the saved override text equals the inherited label
    (`redundant: true`, marked **Matches inherited** so designers can spot a
    pinned override that would otherwise mask future lower-layer renames).
  - **Excludes owner definitions** (`owner == L`). Selecting `ISV` always
    returns an empty list because `ISV` defines its fields rather than
    overriding a lower layer.
  - **Excludes options-only patches and unpatched fields** where the selected
    layer appends choice options without setting a label override, or does not
    patch the field.
- **Through the selected layer only.** Composition and inherited-label lookup
  inspect only layers up to and strictly below the selected layer (`<= L` and
  `< L`). Fields and label overrides from higher layers (`> L`) are never read
  or disclosed.
- **Saved state, drafts, and linking to Layer history.** Each row shows the
  current saved label on the selected layer (plus **Matches inherited** when
  redundant, and **Inheriting label on save** when staged to revert in the
  current draft), `Inherited: <label> (from <layer>)`, the stable field ID and
  `Owner: <layer>`, and a **Layer history** button. The panel reflects saved
  state only: when the draft is dirty, it notes `"Your unsaved changes are not
  included."` Choosing **Layer history** on a row opens the existing field
  provenance panel for that field on the selected layer without modifying or
  losing unsaved draft edits or pending `inherit_labels`, and **Refresh**
  reloads the saved inventory without touching the draft. There are no bulk
  write or batch revert actions.
- **Empty, error, and narrow-screen layout.** A layer with no saved local label
  overrides shows `"No saved local label overrides on <layer>."` Stale revisions
  (`409`), permission refusals (`403`) and transient errors report inline while
  keeping **Refresh** enabled for retry, and stale async responses from an
  earlier layer, revision or session are discarded. Closing **Layer history**
  returns focus to the button that opened it. The panel is keyboard-accessible
  and readable at 360 pixels wide with wrapped monospace field IDs.

The API is described in [web-contract.md](web-contract.md#022-field-layer-history),
[web-contract.md](web-contract.md#023-restore-inherited-field-labels) and
[web-contract.md](web-contract.md#024-saved-label-overrides-inventory), and
the web guide in [web.md](web.md#field-layer-history-designer-tab) and
[web.md](web.md#saved-label-overrides-designer-tab).
