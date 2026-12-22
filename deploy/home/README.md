# Formalys Home launcher

This directory is the Linux x86-64 launcher for a fresh Formalys 1.0 instance.
It does not migrate 0.32 state. A kit pointed at a 0.32 folder stops before any
write, names the folder, and leaves the old files unchanged.

## Init

`init` asks for:

- instance name
- environment (`DEV`, `UAT` or `PROD`)
- HTTPS origin
- owner email

It then asks for a Master Admin password or a one-time setup code.
Installation never asks for SSO. Provider settings are configured later by the
Master Admin.

There is no default name, email or password. Init does not issue an access key.

Unattended init uses flags or `FORMALYS_*` variables:

```bash
./formalys-home init --unattended \
  --instance records --env DEV --origin https://formalys.test:18443 \
  --owner-email owner@example.test --password-file ./owner-password
```

`--setup-code` prints a one-time code once. Keep password files outside logs.

## State

Set `FORMALYS_HOME` to the private state directory. The ready marker is
`instance.json`. The database is `web.db`. The encryption key stays in
`encryption.key`; backups record only `encryption.key-id`.

Provider client secrets live in 0600 files in the state directory. They are
never stored in the database. A backup copies `web.db`, `files/` and
configuration, records the encryption key ID, and excludes `encryption.key`
and every provider secret file. The backup manifest states both exclusions.

## Commands

`start`, `serve`, `status`, `stop`, `backup`, `verify-backup`, `recover`,
`setup-code`, `recover-owner`, `key-export`, `move-origin`, and the signed
update commands keep the same operational shape as earlier kits. `verify-backup`
and `recover` check schema 11, integrity, exactly one owner or a pending claim,
file checksums and the key ID. They do not use an account key file.

`update-operator grant` records the owner account ID. An owner transfer moves
ownership immediately. Run `./formalys-home update-operator grant` on the host
to authorize the new owner to manage browser updates.

A host operator can install and apply an unsigned local kit through the command
line. Use this only for a kit you trust as much as the host itself. Browser
updates and rollbacks require a signed release bundle.

## Historical developer checks

The following smoke scripts require a debug build of the old web server.
They are retired from release-kit acceptance.

- `scripts/catalog-smoke.py`
- `scripts/csv-import-smoke.py`
- `scripts/designer-evolve-smoke.py`
- `scripts/field-ids-smoke.py`
- `scripts/history-smoke.py`
- `scripts/impact-smoke.py`
- `scripts/impact-summary-smoke.py`
- `scripts/label-inherit-smoke.py`
- `scripts/label-overrides-smoke.py`
- `scripts/members-smoke.py`
- `scripts/my-access-smoke.py`
- `scripts/my-sessions-smoke.py`
- `scripts/portable-cores-smoke.py`
- `scripts/provenance-smoke.py`
- `scripts/public-origin-smoke.py`
- `scripts/records-smoke.py`
- `scripts/report-smoke.py`
- `scripts/shared-cores-smoke.py`
- `scripts/sso-links-smoke.py`
- `scripts/sso-preflight-smoke.py`
- `scripts/views-smoke.py`
- `scripts/web-smoke.py`
