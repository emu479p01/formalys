# Encrypted fields for functions

[Documentation index](README.md)

By default no script, hook, event handler or function sees an encrypted field. The Master Admin can name, per function, the encrypted fields that function may read and write. Nothing else changes: the artifact, the export and the package never carry the grant.

## Contents

- [For the Master Admin](#for-the-master-admin)
- [Routes (owner only)](#routes-owner-only)
- [Refusals](#refusals)

## For the Master Admin

A function that is given an encrypted field can read its clear value, and it can write a new value, but only while the person who runs it holds Read (for reads) or Update (for writes) on that table and row. Every call that reads a clear value writes one audit row with the person, the function, the table, the fields and the number of records; the value is never written. Function extensions run as part of their function and share its permission, and the change preview shows the named fields whenever the code of such a function changes or is removed. Table hooks and events that fire during the function never receive the value. The server replaces a clear value with the mask in any result, error or log of that call, and it ignores values shorter than four characters. This is a safety net, not a guarantee: a function can still transform a value, send it out, or copy it into an open field, so name only the fields the function really needs.

## Routes (owner only)

| Method | Path | Meaning |
| --- | --- | --- |
| GET | `/api/system/functions/{name}/secret-fields` | List the grants of a function, with the note above. Unknown function: 404. |
| POST | `/api/system/functions/{name}/secret-fields` | Body `{"table": "...", "field": "..."}`. Creates the grant (201), or returns 200 if it exists. Refused with 422 for an unknown table or field and for a field that is not encrypted. |
| DELETE | `/api/system/functions/{name}/secret-fields/{table}/{field}` | Removes the grant (200). Unknown grant: 404. |

Every grant and revocation is audited. Non-owners get the owner-only answer (403).

Removing a function, a table or a field removes its grants in the same metadata change. A function created later with the same name starts without any grant.

## Refusals

- A function reads an encrypted field that is not named: the value is `null`.
- A function writes a non-null value to an encrypted field that is not named: refused. The owner gets 403 naming the field; anyone else gets the same answer as for a missing function.
- A caller without Read on the table: the query is refused as for a missing record.
- A grant is read again on every host call, so a revocation applies to the next call of a running function.
