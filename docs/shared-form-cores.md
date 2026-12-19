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

Core package transport between instances and core-version rollback are
planned separately. Record JSON and CSV transfer continue to transfer
records.
