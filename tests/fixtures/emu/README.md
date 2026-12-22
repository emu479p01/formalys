# Transport fixtures

EmuFramework 1.4.8, commit 767906e, generated these three synthetic envelopes
with createMetadataPackage in packages/server/src/metadataPackage.ts. The clock
was fixed at 2026-12-21T00:00:00.000Z. The examples exercise Unicode, escaped
text, fractional dimensions and JavaScript number formatting. They test package
checksums and scope, not a complete installable app. The report source table is
intentionally absent.

The compatibility check reads each envelope with Rust unpack, changes the
frameworkVersion to 1.0.0, serializes with pack, and passes the new JSON through
Emu's parseMetadataPackage. This tests transport only. The separate runtime
gate requires import, application, reload and actual artifact use.

`unicode.json` is an app export with decimals, Unicode text and numeric-looking
keys, written by the same pinned code with synthetic data.
