# Data engine contract

[Documentation index](README.md)

Formalys keeps Emu's record API except for two reserved names.

- Optimistic versions use the physical column `FW_RowVersion` and the JSON key
  `sys_version` on read, `PATCH` and draft save. A table may therefore define a
  user field named `version`.
- Header-and-lines writes use the body key `_fw_lines`, so a table may define a
  user field named `lines`.

The encryption key file is `field-encryption.key` in the instance state
directory. The key ID is derived from the key bytes. A missing or mismatched
key fails closed and names the file, never the key material.

`GET /api/data/{table}?lookup=1&ids=1,2,3` fetches display labels for up to
200 whole-number record IDs in one request. Invalid or oversized `ids` return
HTTP 422. Policy and row scope apply identically to normal lookup; missing or
disallowed IDs are omitted from `data`.
