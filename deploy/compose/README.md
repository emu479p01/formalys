# Formalys Compose kit

This kit installs a fresh Formalys 1.0 instance. It does not upgrade a 0.32
volume. If the image is pointed at 0.32 state, start-up refuses before any
write and names the volume.

## Settings

Copy `.env.example` to `.env` and set every identity value. There is no default
instance name, owner email or password. Installation never asks for SSO.

| Variable | Meaning |
|---|---|
| `FORMALYS_INSTANCE` | Instance name |
| `FORMALYS_ENV` | `DEV`, `UAT` or `PROD` |
| `FORMALYS_ORIGIN` | HTTPS origin |
| `FORMALYS_OWNER_EMAIL` | Master Admin email |
| `FORMALYS_PASSWORD_FILE` | Master Admin password file, or use `FORMALYS_SETUP_CODE=1` |

The Compose project and volume default to `formalys-<instance>`, so a new
instance does not reuse another volume.

## Operation

```bash
docker compose up -d --build --wait
```

Backup, verify-backup, recover and signed updates use the same entrypoint
commands as the Home launcher. Stop the service before backup, recover or
`update-apply`.

A backup set contains `web.db`, `files/`, configuration and the encryption key
ID. It never contains `encryption.key` or provider secret files. The backup
manifest states both exclusions.
